//! The kind of AMR with wider sound, with 16 kHz. Most of it works with 12.8 kHz.

mod gains;
mod lines;
mod noise;
mod output;
mod pulses;
mod tables;

use super::fixed::*;
use super::pause::State;
use super::Kind;
use crate::bits::BitReader;
use crate::error::Result;
use gains::{Damage, Gains};
use lines::Lines;
use noise::Noise;
use output::{Output, Part};
use pulses::Spreader;

/// The samples of a packet, and of each of its four parts.
const PACKET: usize = 320;
const HIGH_PART: usize = PACKET / 4;
/// The same with 12.8 kHz.
const LOW_PACKET: usize = 256;
const PART: usize = LOW_PACKET / 4;
const ORDER: usize = 16;
/// The lines for the highest notes of 6.6 kbit/s.
const ORDER_HIGH: usize = 20;
/// The number of the highest bitrate, 23.85 kbit/s.
const HIGHEST: usize = 8;

/// The shortest and the longest time after which sound repeats, in samples.
const SHORTEST: i16 = 34;
const LONGEST: i16 = 231;
/// The old sound that is needed: that and a bit more for the filter.
const OLD: usize = LONGEST as usize + 17;

#[derive(Clone, Debug)]
pub struct Decoder {
    now: Box<Now>,
    rate: usize,
    /// Whether the last packet was one to start again.
    restarted: bool,
}

#[derive(Clone, Debug)]
struct Now {
    lines: lines::Memory,
    last_lines: Lines,
    /// Missing if there was no speech before.
    cosines: Option<Lines>,
    noise: Noise,
    output: Output,
    gains: Gains,
    spreader: Spreader,
    /// The sound before the filter, and how far it is shifted to the left.
    sound: [i16; OLD + PART],
    left: i32,
    /// How far the last four parts could be.
    rooms: [i32; 4],
    /// How much less high notes the pulses have.
    tilt: i16,
    steady_gain: i32,
    lag: i16,
    /// The lags of the last intact parts.
    lags: [i16; 5],
    random_lag: i16,
    random_pulses: i16,
    was_damaged: bool,
    /// Goes up with each damaged packet, but not over 6.
    damaged: usize,
    /// The packets since somebody spoke.
    silent: i16,
}

impl Now {
    fn new() -> Self {
        Now {
            lines: lines::Memory::new(),
            last_lines: tables::FIRST_LINES,
            cosines: None,
            noise: Noise::new(),
            output: Output::new(),
            gains: Gains::new(),
            spreader: Spreader::new(),
            sound: [0; OLD + PART],
            left: 8,
            rooms: [8; 4],
            tilt: 0,
            steady_gain: 0,
            lag: 64,
            lags: [64; 5],
            random_lag: 21845,
            random_pulses: 21845,
            was_damaged: false,
            damaged: 0,
            silent: 0,
        }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder { now: Box::new(Now::new()), rate: 0, restarted: true }
    }

    /// Decodes a packet. The bitrate is the number in its first byte.
    pub fn decode(&mut self, kind: Kind, rate: usize, bits: &mut BitReader) -> Result<Vec<i32>> {
        let mut sorted = [0; 60];
        let mut restart = false;
        let speech = matches!(kind, Kind::Speech | Kind::BadSpeech);
        if speech {
            self.rate = rate;
            for &place in order(rate) {
                let place = usize::from(place);
                sorted[place / 8] |= u8::from(bits.flag()?) << (7 - place % 8);
            }
            restart = is_restart(rate, &sorted, self.restarted);
        }
        let samples = if restart && self.restarted {
            vec![8; PACKET]
        } else if speech || kind == Kind::Missing {
            self.now.decode(kind, self.rate, &mut BitReader::new(&sorted))?
        } else {
            self.now.decode(kind, self.rate, bits)?
        };
        self.restarted = restart;
        if restart {
            *self.now = Now::new();
        }
        Ok(samples.into_iter().map(|sample| i32::from(sample & !3)).collect())
    }
}

impl Now {
    fn decode(&mut self, kind: Kind, rate: usize, bits: &mut BitReader) -> Result<Vec<i16>> {
        let last_state = self.noise.pause.state;
        let state = self.noise.pause.next_state(kind);
        let damaged = matches!(kind, Kind::BadSpeech | Kind::Missing);
        let mut samples = Vec::with_capacity(PACKET);
        if state != State::Speech {
            let (sound, lines) = self.noise.make(state, bits)?;
            let part = Part {
                filter: &lines::filter(&lines::cosines(&lines), true),
                left: 0,
                lines: None,
                gain: (rate == HIGHEST && !damaged).then_some(1),
                silent: self.silent > 0,
                highest: rate == HIGHEST,
            };
            for sound in sound.chunks_exact(PART) {
                let sound = sound.try_into().expect("this is one part");
                samples.extend(self.output.apply(&part, sound));
            }
            self.forget_speech();
            self.last_lines = lines;
            self.noise.pause.state = state;
            return Ok(samples);
        }

        self.damaged = if damaged { (self.damaged + 1).min(6) } else { self.damaged / 2 };
        if last_state != State::Speech {
            self.damaged = 5;
            self.was_damaged = last_state == State::Fading;
        }
        let speaks = bits.flag()?;
        if !damaged {
            self.silent = if speaks { 0 } else { self.silent.saturating_add(1) };
        }
        let damage = damaged.then_some(Damage {
            lost: kind == Kind::Missing,
            count: self.damaged,
            silent: self.silent,
        });

        let old_lines = self.last_lines;
        let lines = if damaged {
            bits.skip(if rate == 0 { 36 } else { 46 })?;
            self.lines.guess(&old_lines)
        } else {
            self.lines.read(rate == 0, bits)?
        };
        let cosines = lines::cosines(&lines);
        let filters = lines::filters(&self.cosines.unwrap_or(cosines), &cosines);
        self.cosines = Some(cosines);
        self.last_lines = lines;
        let steadiness = lines::steadiness(&lines, &old_lines);

        let mut least_lag = 0;
        for (index, filter) in filters.iter().enumerate() {
            let whole = index == 0 || index == 2 && rate > 0;
            let (lag, quarters) = read_lag(rate <= 1, whole, &mut least_lag, bits)?;
            let sound = self.part(rate, damage, (lag, quarters), steadiness, bits)?;
            if rate > 0 {
                self.output.forget_highest_lines();
            }
            let gain = if rate == HIGHEST { Some(bits.bits(4)? as usize) } else { None };
            let part = Part {
                filter,
                left: self.left,
                lines: (rate == 0).then(|| lines::at_part(&old_lines, &lines, index)),
                gain: gain.filter(|_| !damaged),
                silent: self.silent > 0,
                highest: rate == HIGHEST,
            };
            samples.extend(self.output.apply(&part, &sound));
        }

        // Noise goes on with the loudness of the whole packet.
        let mut packet: [i16; LOW_PACKET] =
            *self.sound.last_chunk().expect("there is more old sound than a packet");
        move_all(&mut packet, -self.left);
        self.noise.remember(&lines, &packet);
        self.noise.pause.state = State::Speech;
        self.was_damaged = damaged;
        Ok(samples)
    }

    /// Decodes the sound of a part before the filter.
    fn part(
        &mut self,
        rate: usize,
        damage: Option<Damage>,
        lag: (i16, i16),
        steadiness: i16,
        bits: &mut BitReader,
    ) -> Result<[i16; PART]> {
        let lost = damage.is_some_and(|damage| damage.lost);
        let (mut lag, mut quarters) = lag;
        if damage.is_some() {
            lag = self.guess_lag(lag, lost);
            quarters = 0;
        }

        // The sound that repeats, with less high notes if a bit says so
        let after = self.repeat(lag as usize, quarters);
        if !lost && (rate <= 1 || !bits.flag()?) {
            let mut all = [0; PART + 2];
            all[..=PART].copy_from_slice(&self.sound[OLD - 1..]);
            all[PART + 1] = after;
            for (sample, near) in self.sound[OLD..].iter_mut().zip(all.windows(3)) {
                *sample = round(mac(mac(wide(5898, near[0]), 20972, near[1]), 5898, near[2]));
            }
        }

        // The pulses, which repeat too if the sound does it quickly
        let mut pulses = if lost {
            std::array::from_fn(|_| random(&mut self.random_pulses) >> 3)
        } else {
            pulses::read(rate, bits)?
        };
        for i in (1..PART).rev() {
            pulses[i] = round(msu(i32::from(pulses[i]) << 16, pulses[i - 1], self.tilt));
        }
        let pulse_lag = (lag + i16::from(quarters > 2)) as usize;
        for i in pulse_lag..PART {
            pulses[i] = round(mac(i32::from(pulses[i]) << 16, pulses[i - pulse_lag], 27853));
        }

        let low = rate <= 1;
        let code = bits.bits(if low { 6 } else { 7 })? as usize;
        let (pitch_gain, pulse_gain) = match damage {
            Some(damage) => self.gains.guess(damage, &pulses),
            None => self.gains.read(low, code, self.was_damaged, &pulses),
        };

        // Uses as many bits as possible without going over the limits.
        let most = self.rooms.into_iter().fold(8, i32::min);
        let left = room_below(pulse_gain).min(most).max(0);
        move_all(&mut self.sound, left - self.left);
        self.left = left;
        if damage.is_none() {
            self.lags.rotate_right(1);
            self.lags[0] = lag;
            self.lag = lag;
        }

        let old: [i16; PART] = *self.sound.last_chunk().expect("this is one part");
        let quiet = old.map(eighth);
        let strength = pitch_gain.saturating_mul(2);
        let voiced = voice(&quiet, pitch_gain, &pulses, round(shift(pulse_gain, left)));
        self.tilt = (voiced >> 2) + 8192;
        let new = mix(&old, pitch_gain, &pulses, round(shift(pulse_gain, left)));
        self.sound[OLD..].copy_from_slice(&new);
        let largest = new.iter().fold(1, |largest, &x| largest | x.saturating_abs());
        self.rooms.rotate_right(1);
        self.rooms[0] = room16(largest) + left - 1;

        // What is heard is a bit different from what is repeated.
        self.spreader.apply(rate, &mut pulses, (pulse_gain >> 16) as i16, pitch_gain);
        let pulse_gain = self.keep_steady(pulse_gain, mul(steadiness, 16384 - (voiced >> 1)));
        let sharpness = (voiced >> 3) + 4096;
        let pulses: [i16; PART] = std::array::from_fn(|i| {
            let near = |i: usize| pulses.get(i).copied().unwrap_or(0);
            let sum = msu(i32::from(pulses[i]) << 16, near(i + 1), sharpness);
            round(msu(sum, near(i.wrapping_sub(1)), sharpness))
        });
        let mut heard = mix(&old, pitch_gain, &pulses, round(shift(pulse_gain, left)));
        if low && strength > 16384 {
            let stronger: [i16; PART] = std::array::from_fn(|i| {
                let more = round(wide(mul(quiet[i], strength), pitch_gain) >> 1);
                more.saturating_add(heard[i])
            });
            heard = keep_loudness(&heard, &stronger);
        }
        Ok(heard)
    }

    /// Makes the next part from what was `lag` samples and some quarters before. Returns one more
    /// sample.
    fn repeat(&mut self, lag: usize, quarters: i16) -> i16 {
        let mut sound = [0; OLD + PART + 1];
        // Makes room for the new part.
        sound[..OLD].copy_from_slice(&self.sound[PART..]);
        let (lag, filter) = if quarters > 0 { (lag + 1, quarters as usize - 1) } else { (lag, 3) };
        for i in OLD..=OLD + PART {
            let sum = (tables::BETWEEN[filter].iter().zip(&sound[i - lag - 15..]))
                .fold(0, |sum, (&factor, &x)| sum + i32::from(factor) * i32::from(x));
            sound[i] = ((sum + 0x2000) >> 14).clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        }
        self.sound.copy_from_slice(&sound[..OLD + PART]);
        sound[OLD + PART]
    }

    /// Finds a lag for a damaged packet. What the packet says can be right.
    fn guess_lag(&mut self, lag: i16, lost: bool) -> i16 {
        let mut sorted = self.lags;
        sorted.sort_unstable();
        let [least, _, middle, next, most] = sorted;
        let gains = self.gains.good_pitch;
        let least_gain = gains.into_iter().fold(i16::MAX, i16::min);
        let (even, clear) = (most - least < 10, gains[4] > 8192 && gains[3] > 8192);
        if !lost {
            let between = lag > least && lag < most;
            let mean = mul(self.lags.iter().sum(), 6554);
            if even && lag > least - 5 && lag < most + 5
                || clear && (lag - self.lags[0]).abs() < 10
                || least_gain < 6554 && gains[4] == least_gain && between
                || most - least < 70 && between
                || lag > mean && lag < most
            {
                return lag;
            }
        }
        let guess = if least_gain > 8192 && even && lost {
            self.lag
        } else if clear || least_gain > 8192 && even {
            self.lags[0]
        } else {
            let range = (most - middle).min(40);
            let change = mul(range >> 1, random(&mut self.random_lag));
            mul(middle + next + most, 10923) + change
        };
        guess.clamp(least, most)
    }

    /// Keeps the gain of the pulses even in noise. `share` is how much that is done.
    fn keep_steady(&mut self, gain: i32, share: i16) -> i32 {
        self.steady_gain = if gain < self.steady_gain {
            gain.saturating_add(mul_long(gain, 6226)).min(self.steady_gain)
        } else {
            mul_long(gain, 27536).max(self.steady_gain)
        };
        mul_long(gain, 32767 - share).saturating_add(mul_long(self.steady_gain, share))
    }

    /// Starts again after noise.
    fn forget_speech(&mut self) {
        self.sound = [0; OLD + PART];
        self.lines.forget();
        self.lag = 64;
        self.cosines = None;
        self.steady_gain = 0;
        self.tilt = 0;
        self.spreader = Spreader::new();
        self.left = 8;
        self.rooms = [8; 4];
    }
}

/// Where the bits of a packet belong.
fn order(rate: usize) -> &'static [u16] {
    match rate {
        0 => &tables::ORDER_660,
        1 => &tables::ORDER_885,
        2 => &tables::ORDER_1265,
        3 => &tables::ORDER_1425,
        4 => &tables::ORDER_1585,
        5 => &tables::ORDER_1825,
        6 => &tables::ORDER_1985,
        7 => &tables::ORDER_2305,
        _ => &tables::ORDER_2385,
    }
}

/// Encoders send a certain packet to start again. If they do it twice, only the first half of the next
/// one is the same.
fn is_restart(rate: usize, packet: &[u8; 60], half: bool) -> bool {
    let (start, size): (&[i16], usize) = match rate {
        0 => (&tables::RESTART_660, 63),
        1 => (&tables::RESTART_885, 81),
        2 => (&tables::RESTART_1265, 100),
        3 => (&tables::RESTART_1425, 108),
        4 => (&tables::RESTART_1585, 116),
        5 => (&tables::RESTART_1825, 128),
        6 => (&tables::RESTART_1985, 136),
        7 => (&tables::RESTART_2305, 152),
        _ => (&tables::RESTART_2385, 473),
    };
    let size = if half || rate == HIGHEST { size } else { order(rate).len() };
    (0..size).all(|i| {
        // The gains of the highest notes can be different.
        let gain = rate == HIGHEST && matches!(i, 152..=155 | 257..=261 | 367..=370);
        gain || i16::from(packet[i / 8] >> (7 - i % 8) & 1) == start[i / 15] >> (14 - i % 15) & 1
    })
}

/// Reads after which time the sound repeats: in samples and quarters of them. It is either stored
/// whole, or as the distance from the least one that is near the last whole one.
fn read_lag(low: bool, whole: bool, least: &mut i16, bits: &mut BitReader) -> Result<(i16, i16)> {
    let quarters = |code: i16| (code >> 2, code & 3);
    let halves = |code: i16| (code >> 1, (code & 1) * 2);
    if !whole {
        let (more, rest) =
            if low { halves(bits.bits(5)? as i16) } else { quarters(bits.bits(6)? as i16) };
        return Ok((*least + more, rest));
    }
    // Short lags have quarters, and the longest have none.
    let code = bits.bits(if low { 8 } else { 9 })? as i16;
    let (from_halves, from_whole) = if low { (SHORTEST, 92) } else { (128, 160) };
    let first = (from_halves - SHORTEST) * 4;
    let second = first + (from_whole - from_halves) * 2;
    let (from, (more, rest)) = if code < first {
        (SHORTEST, quarters(code))
    } else if code < second {
        (from_halves, halves(code - first))
    } else {
        (from_whole, (code - second, 0))
    };
    *least = (from + more - 8).clamp(SHORTEST, LONGEST - 15);
    Ok((from + more, rest))
}

/// Random numbers, which are always the same.
fn random(last: &mut i16) -> i16 {
    *last = last.wrapping_mul(31821).wrapping_add(13849);
    *last
}

fn eighth(sample: i16) -> i16 {
    ((i32::from(sample) + 4) >> 3) as i16
}

/// Twice the sum of all squares, as large as possible, and the power of two that belongs to it.
fn loudness(samples: &[i16]) -> (i32, i32) {
    let sum = samples.iter().fold(1, |sum, &x| mac(sum, x, x));
    let room = room(sum);
    (sum << room, 30 - room)
}

/// How far a gain can be shifted to the left.
fn room_below(gain: i32) -> i32 {
    (0..8).find(|&left| i64::from(gain) << left >= 0x0800_0000).unwrap_or(8)
}

/// Shifts sound to the left, or to the right.
fn move_all(sound: &mut [i16], left: i32) {
    if left != 0 {
        sound.iter_mut().for_each(|x| *x = round(shift(i32::from(*x) << 16, left)));
    }
}

/// Puts the repeated sound and the pulses together.
fn mix(sound: &[i16; PART], gain: i16, pulses: &[i16; PART], pulse_gain: i16) -> [i16; PART] {
    std::array::from_fn(|i| {
        let pulse = shift(wide(pulses[i], pulse_gain), 5);
        round(shift(mac(pulse, sound[i], gain), 1))
    })
}

/// Whether there is more of the repeated sound or of the pulses, from 32767 to -32767.
fn voice(sound: &[i16; PART], gain: i16, pulses: &[i16; PART], pulse_gain: i16) -> i16 {
    let (first, first_exponent) = loudness(sound);
    let square = wide(gain, gain);
    let gain_room = room(square);
    let first = mul((first >> 16) as i16, (square << gain_room >> 16) as i16);
    let first_exponent = first_exponent + 6 - gain_room - 10;
    let (second, second_exponent) = loudness(pulses);
    let pulse_room = room16(pulse_gain);
    let pulse_gain = shift16(pulse_gain, pulse_room);
    let second = mul((second >> 16) as i16, mul(pulse_gain, pulse_gain));
    let second_exponent = second_exponent - 2 * pulse_room;
    let (first, second) = match first_exponent - second_exponent {
        more @ 0.. => (first >> 1, second >> (more + 1).min(15)),
        less => (first >> (1 - less).min(15), second >> 1),
    };
    let sum = first + second + 1;
    match first - second {
        more @ 0.. => div(more, sum),
        less => -div(-less, sum),
    }
}

/// Gives new sound the loudness of the old.
fn keep_loudness(old: &[i16; PART], new: &[i16; PART]) -> [i16; PART] {
    let energy = |samples: &[i16]| samples.iter().fold(0, |sum, &x| mac(sum, x >> 2, x >> 2));
    let (new_energy, old_energy) = (energy(new), energy(old));
    if new_energy == 0 {
        return *new;
    }
    let gain = if old_energy == 0 {
        0
    } else {
        let (new_room, old_room) = (room(new_energy) - 1, room(old_energy));
        let ratio = div(round(shift(new_energy, new_room)), round(shift(old_energy, old_room)));
        let ratio = shift(shift(ratio.into(), 7), old_room - new_room);
        let room = room(ratio);
        let (root, exponent) = inverse_root(ratio << room, 31 - room);
        round(shift(shift(root, exponent), 9))
    };
    new.map(|x| (shift(i32::from(x) * i32::from(gain), 3) >> 16) as i16)
}
