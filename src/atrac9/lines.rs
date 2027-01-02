//! From lines to samples.

use super::tables::{COPY, NOISE_3, NOISE_4, NOISE_5, SLOPE, SLOPE_START, THREE};
use super::MOST;
use crate::bits::BitReader;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use std::f64::consts::PI;
use std::ops::Range;

/// The most units of lines.
pub const UNITS: usize = 30;

/// Where the lines of a unit are.
pub fn unit(i: usize) -> Range<usize> {
    const STARTS: [usize; UNITS + 1] = [
        0, 2, 4, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80, 88, 96, 112, 128,
        144, 160, 176, 192, 208, 224, 240, 256,
    ];
    STARTS[i]..STARTS[i + 1]
}

/// The factor for a loudness from 0 to 31.
pub fn loudness(value: i32) -> f32 {
    ((value - 15) as f32).exp2()
}

/// How the highest frequencies are made from lower ones.
#[derive(Clone, Debug, Default)]
pub struct Extension {
    mode: usize,
    values: [usize; 4],
    noise: Option<[u16; 4]>,
}

const DAMAGED: DecodeError = DecodeError::Invalid("the extension of an ATRAC9 packet is damaged");

/// The ends of the first two parts, and a number for how many bands are added, by the units below.
fn parts(units: usize) -> Option<(usize, usize, usize)> {
    const PARTS: [(usize, usize, usize); 8] = [
        (16, 21, 0),
        (18, 22, 1),
        (20, 22, 2),
        (21, 22, 3),
        (21, 22, 3),
        (23, 24, 4),
        (23, 24, 4),
        (24, 24, 5),
    ];
    PARTS.get(units.checked_sub(13)?).copied()
}

impl Extension {
    /// Reads the extension of all channels. Gives whether there is one.
    pub fn read(
        channels: &mut [Extension],
        units: usize,
        is_used: bool,
        bits: &mut BitReader,
    ) -> Result<bool> {
        let mut kind = 0;
        if is_used {
            kind = parts(units).ok_or(DAMAGED)?.2;
            match channels {
                [_, second] => second.read_mode(kind, bits)?,
                _ => bits.skip(1)?,
            }
        }
        if !bits.flag()? {
            return Ok(false);
        }
        if !is_used {
            bits.skip(2)?;
            let size = bits.size(5)?;
            bits.skip(size)?;
            return Ok(false);
        }
        channels[0].read_mode(kind, bits)?;
        let size = bits.size(5)?;
        let sizes = |mode: usize| -> &[u32] {
            match (mode, kind) {
                (0, 3) => &[5, 4, 3, 3],
                (0, 4) => &[4, 4, 3, 4],
                (0, _) => &[4, 5],
                (1, _) => &[],
                (2, 5) => &[6],
                (2, _) => &[6, 6],
                (3, _) => &[4, 4],
                _ => &[3],
            }
        };
        let needed = channels.iter().flat_map(|channel| sizes(channel.mode)).sum::<u32>();
        if size > 0 {
            if needed as usize > size {
                return Err(DAMAGED);
            }
            for channel in channels {
                for (value, &size) in channel.values.iter_mut().zip(sizes(channel.mode)) {
                    *value = bits.size(size)?;
                }
            }
        } else {
            // The numbers stay as they are, but can be for another mode
            for channel in channels {
                for (value, &size) in channel.values.iter().zip(sizes(channel.mode)) {
                    if value >> size > 0 {
                        return Err(DAMAGED);
                    }
                }
            }
        }
        Ok(true)
    }

    fn read_mode(&mut self, kind: usize, bits: &mut BitReader) -> Result<()> {
        let mode = bits.size(2)?;
        self.mode = if kind > 2 { mode } else { 4 };
        Ok(())
    }

    /// Adds the lines above the ones of these units.
    pub fn apply(&mut self, lines: &mut [f32; MOST], loudness: &[i32; UNITS + 1], units: usize) {
        let Some((second, third, kind)) = parts(units) else { return };
        let total = third.max(22);
        let [a, b, c, end] = [units, second, third, total].map(|i| unit(i).start);
        for (start, end) in [(a, b), (b, c), (c, end)] {
            let (from, to) = lines.split_at_mut(start);
            for (to, from) in to[..end - start].iter_mut().zip(from.iter().rev()) {
                *to = *from;
            }
        }
        let mut change = |range: Range<usize>, factor: f32| {
            lines[range].iter_mut().for_each(|line| *line *= factor);
        };
        let values = self.values;
        match self.mode {
            2 => {
                change(a..b, COPY[values[0]]);
                change(b..c, COPY[values[1]]);
            }
            3 => {
                let mut factor = SLOPE_START[values[0]];
                let slope = SLOPE[values[1]].exp2();
                for i in a..end {
                    factor *= slope;
                    change(i..i + 1, factor);
                }
            }
            4 => {
                let factor = THREE[values[0]];
                change(a..b, 0.707_946_8 * factor);
                change(b..c, 0.501_190_2 * factor);
                change(c..end, 0.354_827_9 * factor);
            }
            1 => {
                self.add_noise(&mut lines[a..end], loudness);
                for i in units..total {
                    let factor = self::loudness(loudness[i]);
                    lines[unit(i)].iter_mut().for_each(|line| *line *= factor);
                }
            }
            _ => {
                // Only the last one of the units has noise, and its loudness is stored
                let last = unit(total - 1);
                self.add_noise(&mut lines[last.start..end], loudness);
                let (tables, used): (&[&[f32]], _) = match kind {
                    3 => (&NOISE_3, [0, 0, 1, 2, 3]),
                    4 => (&NOISE_4, [0, 0, 1, 2, 3]),
                    _ => (&NOISE_5, [0, 1, 1, 0, 0]),
                };
                for i in units..total {
                    let factor = match tables.get(i - units) {
                        _ if i == total - 1 => self::loudness(loudness[units]),
                        Some(table) => table[values[used[i - units]]],
                        None => 0.0,
                    };
                    lines[unit(i)].iter_mut().for_each(|line| *line *= factor);
                }
            }
        }
    }

    fn add_noise(&mut self, lines: &mut [f32], loudness: &[i32; UNITS + 1]) {
        let state = self.noise.get_or_insert_with(|| {
            let seed = (543 * (loudness[8] + loudness[12] + loudness[15] + 1)) as u16;
            let start = 0x4d93u16.wrapping_mul(seed ^ seed >> 14);
            [3, 2, 1, 0u16].map(|i| i.wrapping_sub(start))
        });
        for line in lines {
            let [a, b, c, d] = *state;
            let mix = d ^ d << 5;
            let new = mix ^ a ^ (mix ^ a >> 5) >> 4;
            *state = [new, a, b, c];
            *line = f32::from(new) / 32767.5 - 1.0;
        }
    }
}

/// Makes samples from lines.
#[derive(Clone, Debug)]
pub struct Synthesis {
    transform: Dct4,
    window: Vec<f32>,
}

impl Synthesis {
    /// The number of samples in a frame is a power of 2.
    pub fn new(samples: usize) -> Self {
        let rise = |i: usize| {
            let angle = ((i as f64 + 0.5) / samples as f64 - 0.5) * PI;
            (angle.sin() + 1.0) / 2.0
        };
        let window = (0..samples).map(|i| {
            let (front, back) = (rise(i), rise(samples - 1 - i));
            (front / (front * front + back * back) / 32768.0) as f32
        });
        Synthesis { transform: Dct4::new(samples), window: window.collect() }
    }

    /// Adds the samples of a frame to the channel, and keeps the end for the next one.
    pub fn run(&mut self, lines: &[f32; MOST], overlap: &mut [f32; MOST], channel: &mut Vec<f32>) {
        let samples = self.window.len();
        let half = samples / 2;
        let mut lines = *lines;
        self.transform.run(&mut lines);
        // The transform has each sample twice, with other signs
        let now = lines[half..samples].iter().copied();
        let now = now.clone().chain(now.rev().map(|sample| -sample));
        let sound = now.zip(&self.window).zip(&*overlap);
        channel.extend(sound.map(|((sample, factor), old)| sample * factor + old));
        for (i, old) in overlap[..samples].iter_mut().enumerate() {
            let sample = if i < half { lines[half - 1 - i] } else { lines[i - half] };
            *old = -sample * self.window[samples - 1 - i];
        }
    }
}
