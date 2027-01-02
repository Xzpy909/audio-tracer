//! The band up to 4 kHz, which all Speex has.

use super::filters::{between, correct, flatten, loudness, LowCut, Noise, Pulses, Tone, PARTS};
use super::tables::*;
use super::Low;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The samples of a frame, and of each of its four parts.
const FRAME: usize = 160;
const PART: usize = FRAME / PARTS;
/// The shortest and the longest time after which sound can repeat.
const SHORTEST: usize = 17;
const LONGEST: usize = 144;
/// Where the frame starts in the buffer, which has the sound before too. The sound is one part late, and
/// making speech clearer looks back from there as far as it can.
const NOW: usize = 2 * LONGEST + PART + 6;
/// It also looks a few samples further, where nothing is yet.
const BUFFER: usize = NOW + FRAME + 6;
/// How far apart the frequencies of a filter have to be.
const DISTANCE: f32 = 0.002;

/// How a frame is stored.
struct Mode {
    /// The sound repeats after the same time in the whole frame. Otherwise, each part has its own.
    one_pitch: bool,
    /// How loud it repeats is one number for the frame.
    one_gain: bool,
    /// The bits for the change of the loudness in each part, and what they mean.
    changes: (u32, &'static [f32]),
    /// The frequencies have all corrections.
    exact_lines: bool,
    /// How loud sound repeats, for three neighbours, and the bits for it.
    gains: (u32, &'static [i8]),
    /// The pulses that are added. Without these, it is noise.
    pulses: Option<Pulses>,
    /// There are pulses for a second time, which are more quiet.
    twice: bool,
    /// How much the decoder makes speech clearer.
    clearer: f32,
}

const SOME_CHANGES: (u32, &[f32]) = (1, &[0.70469, 1.05127]);
const MORE_CHANGES: (u32, &[f32]) =
    (3, &[0.061130, 0.163546, 0.310413, 0.428220, 0.555887, 0.719055, 0.938694, 1.326874]);

const fn pulses(table: &'static [i8], size: usize, bits: u32) -> Option<Pulses> {
    Some(Pulses { table, size, bits, has_sign: false })
}

/// Only noise and pulses for a voice.
const VOCODER: Mode = Mode {
    one_pitch: true,
    one_gain: true,
    changes: (0, &[1.0]),
    exact_lines: false,
    gains: (0, &[]),
    pulses: None,
    twice: false,
    clearer: -1.0,
};
const SMALL: Mode = Mode {
    one_pitch: false,
    one_gain: false,
    changes: SOME_CHANGES,
    gains: (5, &PITCH_GAINS_SMALL),
    ..VOCODER
};
const LARGE: Mode =
    Mode { changes: MORE_CHANGES, exact_lines: true, gains: (7, &PITCH_GAINS), ..SMALL };

static MODES: [Mode; 8] = [
    VOCODER,
    Mode {
        one_pitch: true,
        changes: (0, &[1.0]),
        pulses: pulses(&PULSES_10_16, 10, 4),
        clearer: 0.6,
        ..SMALL
    },
    Mode { pulses: pulses(&PULSES_10_32, 10, 5), clearer: 0.55, ..SMALL },
    Mode { pulses: pulses(&PULSES_8_128, 8, 7), clearer: 0.45, ..SMALL },
    Mode { pulses: pulses(&PULSES_5_64, 5, 6), clearer: 0.25, ..LARGE },
    Mode { pulses: pulses(&PULSES_5_256, 5, 8), clearer: 0.15, ..LARGE },
    Mode { pulses: pulses(&PULSES_5_64, 5, 6), twice: true, clearer: 0.05, ..LARGE },
    Mode { pulses: pulses(&PULSES_20_32, 20, 5), clearer: 0.5, ..VOCODER },
];

/// What the vocoder remembers.
#[derive(Clone, Debug, Default)]
struct Voice {
    /// The samples up to the next pulse.
    next: usize,
    last_pulse: f32,
    last_noise: f32,
    average: f32,
}

#[derive(Clone, Debug)]
pub struct Narrow {
    /// The sound before the filter.
    buffer: Vec<f32>,
    /// There are bands above this one.
    has_more: bool,
    lines: [f32; 10],
    /// The next frame does not start from the frequencies of the last one.
    starts: bool,
    factors: [f32; 10],
    tone: Tone<10>,
    low_cut: LowCut,
    noise: Noise,
    voice: Voice,
    /// How often the sound repeated in the last frame, and how loud.
    pitch: usize,
    gain: f32,
    /// How loud it did in the last frames.
    gains: [f32; 3],
    next_gain: usize,
    /// The packets that are missing since the last one.
    missing: u32,
    /// The sender stops sending in pauses, so missing packets are right.
    pub has_pause: bool,
    /// What the band above needs to know of the last filters.
    response: [f32; PARTS],
}

/// One number for how loud sound repeats.
fn whole(gains: [f32; 3]) -> f32 {
    let side = |gain: f32| if gain > 0.0 { gain } else { -0.5 * gain };
    gains[1].abs() + side(gains[0]) + side(gains[2])
}

impl Narrow {
    pub fn new(has_more: bool) -> Self {
        Narrow {
            buffer: vec![0.0; BUFFER],
            has_more,
            lines: [0.0; 10],
            starts: true,
            factors: [0.0; 10],
            tone: Tone([0.0; 10]),
            low_cut: LowCut::default(),
            noise: Noise::new(),
            voice: Voice::default(),
            pitch: 40,
            gain: 0.0,
            gains: [0.0; 3],
            next_gain: 0,
            missing: 0,
            has_pause: false,
            response: [0.0; PARTS],
        }
    }

    /// Makes up a frame for one that is missing.
    pub fn conceal(&mut self) -> Low {
        if self.has_pause {
            return self.pause();
        }
        const QUIETER: [f32; 10] =
            [1.0, 0.961, 0.852, 0.698, 0.527, 0.368, 0.237, 0.141, 0.077, 0.039];
        let fade = QUIETER.get(self.missing as usize).copied().unwrap_or(0.0);
        let mut sorted = self.gains;
        sorted.sort_by(f32::total_cmp);
        self.gain = self.gain.min(sorted[1]);
        let gain = fade * self.gain.min(0.85);
        let level = loudness(&self.buffer[NOW..NOW + FRAME]) * (fade * (1.0 - gain * gain));
        self.buffer.copy_within(FRAME.., 0);
        // The first ones after speech repeat it nearly as it was.
        let change = ((1 + self.missing) as f32 * self.noise.next()) as i32;
        let pitch = (self.pitch as i32 + change).clamp(SHORTEST as i32, LONGEST as i32) as usize;
        for i in NOW..NOW + FRAME {
            self.buffer[i] = gain * self.buffer[i - pitch] + level * self.noise.next();
        }
        self.factors = flatten(&self.factors, 0.98);
        let mut sound = self.buffer[NOW - PART..][..FRAME].to_vec();
        self.tone.apply(&self.factors, &mut sound);
        self.low_cut.apply(false, &mut sound);
        self.missing += 1;
        self.remember_gain(gain);
        self.low(sound, vec![0.0; FRAME])
    }

    fn remember_gain(&mut self, gain: f32) {
        self.gains[self.next_gain] = gain;
        self.next_gain = (self.next_gain + 1) % 3;
    }

    /// A frame without content, which has quiet noise.
    fn pause(&mut self) -> Low {
        self.buffer.copy_within(FRAME.., 0);
        // Most of the last frame is still there.
        let level = loudness(&self.buffer[NOW..NOW + FRAME]);
        for sample in &mut self.buffer[NOW..NOW + FRAME] {
            *sample = level * self.noise.next();
        }
        let mut sound = self.buffer[NOW..NOW + FRAME].to_vec();
        self.tone.apply(&flatten(&self.factors, 0.93), &mut sound);
        self.starts = true;
        self.missing = 0;
        self.low(sound, vec![0.0; FRAME])
    }

    fn low(&self, sound: Vec<f32>, added: Vec<f32>) -> Low {
        let loudness = std::array::from_fn(|i| loudness(&self.buffer[NOW + i * PART..][..PART]));
        Low { sound, added, loudness, response: self.response }
    }

    /// Decodes a frame. `mode` is how it is stored.
    pub fn decode(&mut self, mode: usize, bits: &mut BitReader) -> Result<Low> {
        if mode == 0 {
            return Ok(self.pause());
        }
        let number = mode;
        let mode = MODES.get(mode - 1).ok_or(DecodeError::Invalid("unknown Speex mode"))?;
        let mut lines: [f32; 10] = std::array::from_fn(|i| 0.25 * i as f32 + 0.25);
        correct(bits, &mut lines, &LINES, 0.0039062)?;
        correct(bits, &mut lines[..5], &LINES_LOW, 0.0019531)?;
        if mode.exact_lines {
            correct(bits, &mut lines[..5], &LINES_LOW_MORE, 0.00097656)?;
        }
        correct(bits, &mut lines[5..], &LINES_HIGH, 0.0019531)?;
        if mode.exact_lines {
            correct(bits, &mut lines[5..], &LINES_HIGH_MORE, 0.00097656)?;
        }

        let frame_pitch = if mode.one_pitch { SHORTEST + bits.size(7)? } else { SHORTEST };
        let frame_gain =
            if mode.one_gain { (0.066667 * f64::from(bits.bits(4)?)) as f32 } else { 0.0 };
        let level = (f64::from(bits.bits(5)?) / 3.5).exp() as f32;
        if number == 1 {
            self.has_pause = bits.bits(4)? == 15;
        } else {
            self.has_pause = false;
        }

        self.buffer.copy_within(FRAME.., 0);
        let mut added = vec![0.0; FRAME];
        let mut gain_sum = 0.0;
        let (mut best_pitch, mut best_gain) = (40, 0.0);
        for (part, added) in added.chunks_exact_mut(PART).enumerate() {
            let start = NOW + part * PART;
            let (pitch, gain) = if mode.one_gain {
                let gain = frame_gain.min(0.99);
                for i in start..start + PART {
                    self.buffer[i] = self.buffer[i - frame_pitch] * gain;
                }
                (frame_pitch, gain)
            } else {
                self.repeat(mode, bits, frame_pitch, part)?
            };
            gain_sum += gain;
            // Twice the time or more is often the same sound.
            let is_multiple =
                |one: usize, other: usize| (2..=4).any(|n| (n * one).abs_diff(other) <= n);
            let is_longer = is_multiple(best_pitch, pitch);
            if gain > best_gain && !is_longer
                || gain > 0.6 * best_gain && is_multiple(pitch, best_pitch)
                || 0.67 * gain > best_gain && is_longer
            {
                best_pitch = pitch;
                best_gain = gain.max(best_gain);
            }

            let level = level * mode.changes.1[bits.size(mode.changes.0)?];
            let Some(pulses) = mode.pulses else {
                added.fill_with(|| self.noise.next() * level);
                self.voice(frame_pitch, frame_gain, level, added, start);
                continue;
            };
            pulses.add(bits, level, added)?;
            if mode.twice {
                pulses.add(bits, 0.454545 * level, added)?;
            }
            for (sample, added) in self.buffer[start..].iter_mut().zip(&*added) {
                *sample += added;
            }
        }

        let mut sound = Vec::with_capacity(FRAME);
        if self.missing > 0 {
            // Starts again without a jump.
            let distance: f32 =
                self.lines.iter().zip(&lines).map(|(old, new)| (old - new).abs()).sum();
            let factor = (0.6 * (-0.2 * f64::from(distance)).exp()) as f32;
            self.tone.0 = self.tone.0.map(|value| value * factor);
            self.starts = true;
            let frame = &mut self.buffer[NOW..NOW + FRAME];
            let gain = (level / (loudness(frame) + 1.0)).min(2.0);
            frame.iter_mut().for_each(|sample| *sample *= gain);
            sound.extend_from_slice(&self.buffer[NOW - PART..][..FRAME]);
        } else if mode.clearer > 0.0 {
            for start in [NOW - PART, NOW + PART] {
                make_clearer(&self.buffer, start, best_pitch, mode.clearer, &mut sound);
            }
        } else {
            sound.extend_from_slice(&self.buffer[NOW - PART..][..FRAME]);
        }

        let old = if self.starts { lines } else { self.lines };
        for (part, sound) in sound.chunks_exact_mut(PART).enumerate() {
            self.tone.apply(&self.factors, sound);
            self.factors = between(&old, &lines, part, DISTANCE);
            let pairs = self.factors.chunks_exact(2);
            self.response[part] = 1.0 + pairs.map(|pair| pair[1] - pair[0]).sum::<f32>();
        }
        self.low_cut.apply(self.has_more, &mut sound);
        self.lines = lines;
        self.starts = false;
        self.missing = 0;
        self.pitch = best_pitch;
        self.gain = 0.25 * gain_sum;
        self.remember_gain(self.gain);
        Ok(self.low(sound, added))
    }

    /// Repeats the sound before, with a mix of three neighbours. Gives the time and how loud it is.
    fn repeat(
        &mut self,
        mode: &Mode,
        bits: &mut BitReader,
        frame_pitch: usize,
        part: usize,
    ) -> Result<(usize, f32)> {
        let pitch = if mode.one_pitch { frame_pitch } else { SHORTEST + bits.size(7)? };
        let gains = &mode.gains.1[4 * bits.size(mode.gains.0)?..];
        let mut gains: [f32; 3] = std::array::from_fn(|i| 0.015625 * f32::from(gains[i]) + 0.5);
        if self.missing > 0 && pitch > part * PART {
            // The sound before was made up.
            let limit = if self.missing < 4 { self.gain } else { 0.5 * self.gain }.min(0.95);
            let sum = whole(gains);
            if sum > limit {
                gains = gains.map(|gain| limit / sum * gain);
            }
        }
        let (before, now) = self.buffer.split_at_mut(NOW + part * PART);
        let now = &mut now[..PART];
        now.fill(0.0);
        for (i, gain) in gains.iter().rev().enumerate() {
            let back = pitch + 1 - i;
            for (j, sample) in now.iter_mut().enumerate() {
                let back = if j < back { back } else { back + pitch };
                if j < back {
                    *sample += gain * before[before.len() + j - back];
                }
            }
        }
        now.iter_mut().for_each(|sample| *sample = sample.clamp(-32000.0, 32000.0));
        Ok((pitch, whole(gains)))
    }

    /// Makes a voice of pulses and noise.
    fn voice(&mut self, pitch: usize, gain: f32, level: f32, noise: &[f32], start: usize) {
        let strength = (1.5 * (gain - 0.2)).clamp(0.0, 1.0);
        let voice = &mut self.voice;
        let mut pulses = [0.0; PART];
        while voice.next < PART {
            pulses[voice.next] = ((2 * pitch) as f32).sqrt() * (strength * level);
            voice.next += pitch;
        }
        voice.next -= PART;
        for ((sample, pulse), &noise) in self.buffer[start..].iter_mut().zip(pulses).zip(noise) {
            let value = 0.7 * pulse + 0.3 * voice.last_pulse + (1.0 - 0.85 * strength) * noise
                - 0.15 * strength * voice.last_noise;
            voice.last_pulse = pulse;
            voice.last_noise = noise;
            voice.average = 0.8 * voice.average + 0.2 * value;
            *sample = value - voice.average;
        }
    }
}

fn product(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The sound a time before, or after with a negative one. It looks for the closest match near there.
fn similar(buffer: &[f32], start: usize, pitch: i32) -> Vec<f32> {
    const SIZE: usize = 2 * PART;
    /// Steps of a quarter of a sample.
    const STEPS: [[f32; 7]; 3] = [
        [-0.011915, 0.046995, -0.152373, 0.614108, 0.614108, -0.152373, 0.046995],
        [-0.0324855, 0.0859768, -0.2042986, 0.9640297, 0.208_642, -0.0302054, -0.0063646],
        [-0.0063646, -0.0302054, 0.208_642, 0.9640297, -0.2042986, 0.0859768, -0.0324855],
    ];
    let first = (start as i32 - pitch - 3) as usize;
    let now = &buffer[start..start + SIZE];
    let whole: [f32; 7] = std::array::from_fn(|i| product(now, &buffer[first + i..][..SIZE]));
    let mut best = (whole[0], 0, None);
    for (i, &value) in whole.iter().enumerate() {
        if value > best.0 {
            best = (value, i, None);
        }
    }
    for step in &STEPS {
        for i in 0..7usize {
            let values = (0..7).filter_map(|k| Some(step[k] * whole.get((i + k).checked_sub(3)?)?));
            let value = values.sum();
            if value > best.0 {
                best = (value, i, Some(step));
            }
        }
    }
    let first = first + best.1;
    match best.2 {
        None => buffer[first..first + SIZE].to_vec(),
        Some(step) => buffer[first - 3..].windows(7).take(SIZE).map(|x| product(x, step)).collect(),
    }
}

/// Makes what repeats in half a frame louder, so that there is less noise.
fn make_clearer(buffer: &[f32], start: usize, pitch: usize, amount: f32, sound: &mut Vec<f32>) {
    let now = &buffer[start..start + 2 * PART];
    let pitch = pitch as i32;
    // The sound after is only known for a short time.
    let (other, shares) = if pitch > 40 { (2 * pitch, [0.7, 0.3]) } else { (-pitch, [0.6, 0.6]) };
    let level = (1.0 + product(now, now)).sqrt();
    let low = 0.4 * amount + 0.07;
    let high = 0.5 + 1.72 * (low - 0.07);
    let copies = [(pitch, shares[0]), (other, shares[1])].map(|(pitch, share)| {
        let copy = similar(buffer, start, pitch);
        let size = (1000.0 + product(&copy, &copy)).sqrt();
        let match_ = (product(&copy, now).max(0.0) / level / size).min(1.0);
        let gain = low / (1.0 - high * match_ * match_).max(low);
        (copy, share * gain * (level / size))
    });
    let [(first, first_gain), (second, second_gain)] = copies;
    let begin = sound.len();
    let mixed = now.iter().zip(first).zip(second);
    sound.extend(mixed.map(|((now, a), b)| now + (first_gain * a + second_gain * b)));
    let new = &mut sound[begin..];
    // It stays as loud as it was.
    let new_level = loudness(new).max(1.0);
    let gain = loudness(now).max(1.0).min(new_level) / new_level;
    new.iter_mut().for_each(|sample| *sample *= gain);
}
