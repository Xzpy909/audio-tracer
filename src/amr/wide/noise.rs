//! Background noise, which is made up while nobody speaks.

use super::lines::{self, Lines, GAP};
use super::tables::FIRST_LINES;
use super::{loudness, random, LOW_PACKET, ORDER};
use crate::amr::fixed::*;
use crate::amr::pause::{Pause, State};
use crate::bits::BitReader;
use crate::error::Result;

/// How many packets are remembered.
const HISTORY: usize = 8;

#[derive(Clone, Debug)]
pub struct Noise {
    pub pause: Pause,
    loudness: i16,
    old_loudness: i16,
    lines: Lines,
    old_lines: Lines,
    line_history: [Lines; HISTORY],
    loudness_history: [i16; HISTORY],
    newest: usize,
    random: i16,
    /// For lines that move.
    random_lines: i16,
    moves: bool,
}

impl Noise {
    pub fn new() -> Self {
        Noise {
            pause: Pause::new(State::Speech),
            loudness: 3500,
            old_loudness: 3500,
            lines: FIRST_LINES,
            old_lines: FIRST_LINES,
            line_history: [FIRST_LINES; HISTORY],
            loudness_history: [3500 >> 3; HISTORY],
            newest: 0,
            random: 21845,
            random_lines: 21845,
            moves: false,
        }
    }

    /// Remembers speech, as noise can start with the same loudness.
    pub fn remember(&mut self, lines: &Lines, sound: &[i16]) {
        self.newest = (self.newest + 1) % HISTORY;
        self.line_history[self.newest] = *lines;
        let (whole, fraction) = logarithm(energy(sound) >> 1);
        self.loudness_history[self.newest] = (whole << 7) + (fraction >> 8) - 1024;
    }

    /// Makes the sound before the filter, and the lines for the filter.
    pub fn make(
        &mut self,
        state: State,
        bits: &mut BitReader,
    ) -> Result<([i16; LOW_PACKET], Lines)> {
        if self.pause.starts_from_speech() {
            let next = (self.newest + 1) % HISTORY;
            self.line_history[next] = self.line_history[self.newest];
            self.loudness_history[next] = self.loudness_history[self.newest];
            let sum = self.loudness_history.iter().fold(0i16, |sum, &x| sum.saturating_add(x));
            self.loudness = ((sum >> 1) + 1024).max(0);
            self.lines = std::array::from_fn(|i| {
                (self.line_history.iter().map(|lines| i32::from(lines[i])).sum::<i32>() >> 3) as i16
            });
        }
        if self.pause.describes {
            self.old_lines = self.lines;
            self.old_loudness = self.loudness;
            if self.pause.has_data {
                self.pause.set_pace();
                self.lines = lines::read_noise(bits)?;
                self.loudness = mul((bits.bits(6)? << 9) as i16, 12483);
                self.moves = bits.flag()?;
                if self.pause.is_first() {
                    self.old_lines = self.lines;
                    self.old_loudness = self.loudness;
                }
            }
        }

        // Goes from the last description to the new one.
        let place = self.pause.place(0);
        let rest = 16384 - place;
        let mut level = mac(wide(place, self.loudness), rest, self.old_loudness);
        let mut lines: Lines = std::array::from_fn(|i| {
            let sum = mul(place, self.lines[i]).saturating_add(mul(rest, self.old_lines[i]));
            sum.saturating_mul(2)
        });
        if self.moves {
            self.shake(&mut lines, &mut level);
        }
        let level = level >> 9;
        let level = power((level >> 16) as i16 + 15, (level >> 1 & 0x7fff) as i16);
        let sound = self.noise(level);

        if self.pause.fade(state) {
            self.old_loudness = self.loudness;
            self.loudness = self.loudness.saturating_sub(64);
        }
        Ok((sound, lines))
    }

    /// Moves the lines and the loudness a bit, as in real noise.
    fn shake(&mut self, lines: &mut Lines, level: &mut i32) {
        let mut number = || {
            let first = random(&mut self.random_lines) >> 1;
            first + (random(&mut self.random_lines) >> 1)
        };
        *level = mac(*level, number(), 75).max(0);
        let mut last = 0;
        for (i, line) in lines[..ORDER - 1].iter_mut().enumerate() {
            let size = 256 + 2 * i as i32;
            let change = (i32::from(number()) * size + 0x4000) >> 15;
            let moved = line.saturating_add(change as i16);
            *line = if i == 0 {
                moved.max(GAP)
            } else if moved.saturating_sub(last) < 448 {
                last.wrapping_add(448)
            } else {
                moved
            };
            last = *line;
        }
        lines[ORDER - 2] = lines[ORDER - 2].min(16384);
    }

    fn noise(&mut self, level: i32) -> [i16; LOW_PACKET] {
        let level_room = room(level);
        let level = (level << level_room >> 16) as i16;
        let sound: [i16; LOW_PACKET] = std::array::from_fn(|_| random(&mut self.random) >> 4);
        let (energy, exponent) = loudness(&sound);
        let (root, exponent) = inverse_root(energy, exponent);
        let gain = mul(level, (root >> 16) as i16);
        sound.map(|sample| shift16(mul(sample, gain), exponent + 15 - level_room + 4))
    }
}
