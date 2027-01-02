//! A band on top of another one, which makes the sound twice as wide.

use super::filters::{between, correct, flatten, loudness, Joiner, Noise, Pulses, Tone, PARTS};
use super::tables::*;
use super::Low;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// How far apart the frequencies of a filter have to be.
const DISTANCE: f32 = 0.05;

#[derive(Clone, Debug)]
pub struct Layer {
    /// The samples of a part. A frame has four.
    part: usize,
    /// How loud the band below is copied.
    copy_gain: f32,
    /// The sound before the filter in the last part.
    last: Vec<f32>,
    /// How loud it was.
    level: f32,
    lines: Option<[f32; 8]>,
    factors: [f32; 8],
    tone: Tone<8>,
    joiner: Joiner,
    noise: Noise,
    loudness: [f32; PARTS],
    response: [f32; PARTS],
}

impl Layer {
    pub fn new(part: usize, copy_gain: f32) -> Self {
        Layer {
            part,
            copy_gain,
            last: vec![0.0; part],
            level: 0.0,
            lines: None,
            factors: [0.0; 8],
            tone: Tone([0.0; 8]),
            joiner: Joiner::new(),
            noise: Noise::new(),
            loudness: [0.0; PARTS],
            response: [0.0; PARTS],
        }
    }

    /// Makes up a frame for one that is missing.
    pub fn conceal(&mut self, low: &Low, is_pause: bool) -> Low {
        if !is_pause {
            self.factors = flatten(&self.factors, 0.99);
            self.level *= 0.9;
        }
        let high = (0..PARTS * self.part).map(|_| self.level * self.noise.next()).collect();
        self.without_content(low, high)
    }

    fn without_content(&mut self, low: &Low, mut high: Vec<f32>) -> Low {
        self.lines = None;
        self.tone.apply(&self.factors, &mut high);
        self.join(low, &high, vec![0.0; 2 * high.len()])
    }

    fn join(&mut self, low: &Low, high: &[f32], added: Vec<f32>) -> Low {
        let sound = self.joiner.join(&low.sound, high);
        Low { sound, added, loudness: self.loudness, response: self.response }
    }

    /// Decodes a frame, after the one of the band below.
    pub fn decode(&mut self, low: &Low, is_pause: bool, bits: &mut BitReader) -> Result<Low> {
        let mode = if bits.remaining() > 0 && bits.flag()? { bits.bits(3)? } else { 0 };
        const SMALL: Pulses =
            Pulses { table: &LAYER_PULSES_10_32, size: 10, bits: 5, has_sign: false };
        const LARGE: Pulses =
            Pulses { table: &LAYER_PULSES_8_128, size: 8, bits: 7, has_sign: true };
        let pulses = match mode {
            0 if is_pause => return Ok(self.conceal(low, true)),
            0 => return Ok(self.without_content(low, vec![0.0; PARTS * self.part])),
            1 => None,
            2 if self.part == 40 => Some(SMALL),
            3 | 4 if self.part == 40 => Some(LARGE),
            _ => return Err(DecodeError::Invalid("unknown Speex mode")),
        };
        let mut lines: [f32; 8] = std::array::from_fn(|i| 0.3125 * i as f32 + 0.75);
        correct(bits, &mut lines, &LAYER_LINES, 0.0039062)?;
        correct(bits, &mut lines, &LAYER_LINES_MORE, 0.0019531)?;
        let old = self.lines.unwrap_or(lines);

        let mut high = Vec::with_capacity(PARTS * self.part);
        let mut added = Vec::with_capacity(2 * PARTS * self.part);
        let mut power = 0.0;
        for part in 0..PARTS {
            let factors = between(&old, &lines, part, DISTANCE);
            let pairs = || factors.chunks_exact(2);
            self.response[part] = 1.0 + pairs().map(|pair| pair[0] + pair[1]).sum::<f32>();
            let response = 1.0 + pairs().map(|pair| pair[1] - pair[0]).sum::<f32>();
            // Both bands are as loud where they meet.
            let ratio = (low.response[part] + 0.01) / (response + 0.01);

            let mut sound = vec![0.0; self.part];
            if let Some(pulses) = pulses {
                const GAINS: [f32; 16] = [
                    0.97979, 1.28384, 1.68223, 2.20426, 2.88829, 3.78458, 4.95900, 6.49787,
                    8.51428, 11.15642, 14.61846, 19.15484, 25.09895, 32.88761, 43.09325, 56.46588,
                ];
                let gain = 0.87360 * GAINS[bits.size(4)?] * low.loudness[part] / ratio;
                pulses.add(bits, gain, &mut sound)?;
                if mode == 4 {
                    pulses.add(bits, 0.4 * gain, &mut sound)?;
                }
            } else {
                let gain = (0.125 * (f64::from(bits.bits(5)?) - 10.0)).exp() as f32 / ratio;
                let below = low.added[part * self.part..].chunks_exact(2);
                for (sound, below) in sound.chunks_exact_mut(2).zip(below) {
                    sound[0] = self.copy_gain * below[0] * gain;
                    sound[1] = -(self.copy_gain * below[1] * gain);
                }
            }
            added.extend(sound.iter().flat_map(|&sample| [sample, 0.0]));
            let mut last = std::mem::replace(&mut self.last, sound);
            self.tone.apply(&self.factors, &mut last);
            high.extend(last);
            self.factors = factors;
            self.loudness[part] = loudness(&self.last);
            power += self.loudness[part] * self.loudness[part] / PARTS as f32;
        }
        self.level = power.sqrt();
        self.lines = Some(lines);
        Ok(self.join(low, &high, added))
    }
}
