//! Makes speech clearer: what repeats gets louder than the noise around it.

use super::tables::{HALF, STEPS};
use super::Size;

/// The samples that are made clearer at once.
const BLOCK: usize = 80;
/// The blocks that it keeps, and the samples in them.
const BLOCKS: usize = 8;
const BUFFER: usize = BLOCKS * BLOCK;
/// How many repetitions before and after count.
const AROUND: usize = 3;
/// How much of the sound can change.
const CHANGE: f32 = 0.05;

pub fn product(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// How well sound repeats after a time. It is 0 if it is upside down.
pub fn likeness(now: &[f32], before: &[f32]) -> f32 {
    let match_ = product(now, before);
    if match_ > 0.0 {
        match_ * match_ / product(before, before)
    } else {
        0.0
    }
}

/// The first of the best ones.
pub fn best<T: Copy>(values: impl Iterator<Item = (T, f32)>, first: T) -> T {
    let best = values.fold(
        (first, f32::NEG_INFINITY),
        |best, next| {
            if next.1 > best.1 {
                next
            } else {
                best
            }
        },
    );
    best.0
}

#[derive(Clone, Debug)]
pub struct Clearer {
    buffer: [f32; BUFFER],
    /// After how many samples the sound repeats in each block.
    periods: [f32; BLOCKS],
}

impl Clearer {
    pub fn new() -> Self {
        Clearer { buffer: [0.0; BUFFER], periods: [40.0; BLOCKS] }
    }

    /// Takes the sound of a packet, and gives it back half a block later, or a whole one in large packets.
    /// Also gives the time after which it repeats. `was_lost` is for the packet before.
    pub fn apply(&mut self, size: Size, sound: &mut [f32], was_lost: bool) -> usize {
        let new = BUFFER - sound.len();
        self.buffer.copy_within(sound.len().., 0);
        self.buffer[new..].copy_from_slice(sound);
        let count = sound.len() / BLOCK;
        self.periods.copy_within(count.., 0);

        // Half of the samples are enough to find it.
        let start = BUFFER - count * BLOCK - 120;
        let half: Vec<f32> = (start + 3..BUFFER + 3)
            .step_by(2)
            .map(|end| {
                let factors = HALF.iter().enumerate();
                factors.filter_map(|(i, factor)| Some(factor * self.buffer.get(end - i)?)).sum()
            })
            .collect();
        let mut lag = 0;
        for block in 0..count {
            let start = 60 + block * BLOCK / 2;
            let now = &half[start..start + BLOCK / 2];
            let lags = (10..60).map(|lag| (lag, likeness(now, &half[start - lag..][..BLOCK / 2])));
            lag = 2 * best(lags, 10);
            self.periods[BLOCKS - count + block] = lag as f32;
        }
        if was_lost {
            self.mend(size, sound, count);
        }

        let first = match size {
            Size::Small => BUFFER - 200,
            Size::Large => BUFFER - 320,
        };
        for (i, output) in sound.chunks_exact_mut(BLOCK).enumerate() {
            self.block(first + i * BLOCK, output);
        }
        lag
    }

    /// Mixes the end of made up sound with what the new sound repeats, so that there is no jump.
    fn mend(&mut self, size: Size, sound: &[f32], count: usize) {
        let length = match size {
            Size::Small => BLOCK / 2,
            Size::Large => BLOCK,
        };
        let middle = self.periods[BLOCKS - count] as usize;
        let now = &sound[..length];
        let lags =
            (middle - 1..=middle + 1).map(|lag| (lag, likeness(now, &sound[lag..][..length])));
        let lag = best(lags, middle);
        self.periods[BLOCKS - count - 1] = lag as f32;

        let end = BUFFER - sound.len();
        // The same sound one repetition earlier.
        let mut earlier = vec![0.0; length];
        for i in (0..length).rev() {
            let after = length - i;
            earlier[i] =
                if after <= lag { sound[lag - after] } else { self.buffer[end - (after - lag)] };
        }
        let old = &mut self.buffer[end - length..end];
        let level = (product(&earlier, &earlier) / length as f32).sqrt();
        let old_level = (product(old, old) / length as f32).sqrt();
        if level > 2.0 * old_level && level > 0.0 {
            let limit = 2.0 * old_level / level;
            for (i, sample) in earlier.iter_mut().enumerate() {
                let rise = (i + 10).saturating_sub(length) as f32 / 10.0;
                *sample *= limit + rise * (1.0 - limit);
            }
        }
        for (i, (old, new)) in old.iter_mut().zip(earlier).enumerate() {
            let share = (length - i) as f32 / (length + 1) as f32;
            *old = share * *old + (1.0 - share) * new;
        }
    }

    /// Makes the block that starts here clearer.
    fn block(&self, start: usize, output: &mut [f32]) {
        let nearest = |position: f32, periods: Option<&[f32; BLOCKS]>| {
            let distances = (0..BLOCKS).map(|i| {
                let middle = (40 + i * BLOCK) as f32 - periods.map_or(0.0, |periods| periods[i]);
                (i, -(middle - position).powi(2))
            });
            best(distances, 0)
        };
        let now = &self.buffer[start..start + BLOCK];
        let mut others = [0.0; BLOCK];
        // How much the repetitions count: less when they are further away.
        let weight = |distance: usize| {
            let angle = std::f32::consts::PI * (AROUND + 1 - distance) as f32 / (AROUND + 1) as f32;
            0.5 * (1.0 - angle.cos())
        };
        let mut add = |position: &mut f32, distance: usize| {
            let (found, sound) = self.similar(start, *position);
            *position = found;
            let weight = weight(distance);
            others.iter_mut().zip(sound).for_each(|(other, sample)| *other += weight * sample);
        };

        let mut position = start as f32;
        let mut block = nearest(start as f32 + 39.5, None);
        for distance in 1..=AROUND {
            let period = self.periods[block];
            position -= period;
            block = nearest(position + 40.0 - period, None);
            if position - 2.0 >= 0.0 {
                add(&mut position, distance);
            }
        }
        position = start as f32;
        for distance in 1..=AROUND {
            position += self.periods[nearest(position + 40.0, Some(&self.periods))];
            if position + 82.0 < BUFFER as f32 {
                add(&mut position, distance);
            }
        }

        let power = product(now, now);
        let mut other_power = product(&others, &others);
        let match_ = product(now, &others);
        if other_power < 1.0 {
            other_power = 1.0;
        }
        let gain = (power / other_power).sqrt();
        for (output, other) in output.iter_mut().zip(&others) {
            *output = gain * other;
        }
        let change: f32 = now.iter().zip(&*output).map(|(now, new)| (now - new).powi(2)).sum();
        if change > CHANGE * power {
            // Takes only a part of it.
            let power = power.max(1.0);
            let rest = (other_power * power - match_ * match_) / (power * power);
            let (share, own) = if rest > 0.0001 {
                let share = ((CHANGE - CHANGE * CHANGE / 4.0) / rest).sqrt();
                (share, 1.0 - CHANGE / 2.0 - share * match_ / power)
            } else {
                (0.0, 1.0)
            };
            for ((output, other), now) in output.iter_mut().zip(others).zip(now) {
                *output = share * other + own * now;
            }
        }
    }

    /// Finds the sound near `position` that is most like the block at `start`, in quarters of samples.
    fn similar(&self, start: usize, position: f32) -> (f32, [f32; BLOCK]) {
        let rounded = (position - 0.5) as usize;
        let first = rounded.saturating_sub(2);
        let last = (rounded + 2).min(BUFFER - BLOCK - 1);
        let now = &self.buffer[start..start + BLOCK];
        let matches: Vec<f32> =
            (first..=last).map(|i| product(now, &self.buffer[i..i + BLOCK])).collect();
        let quarters = (0..4 * matches.len()).map(|quarter| {
            let (i, step) = (quarter / 4, quarter % 4);
            // For so few, it only uses the middle of the filter.
            let side = matches.len() / 2;
            let near = (i.saturating_sub(side)..=i + side).take_while(|&j| j < matches.len());
            let value = near.map(|j| matches[j] * STEPS[step][i + 3 - j]);
            (quarter, value.sum())
        });
        let quarter = best(quarters, 0);
        let whole = first + quarter.div_ceil(4);
        let step = &STEPS[4 * quarter.div_ceil(4) - quarter];
        let sound = std::array::from_fn(|i| {
            let samples = step.iter().enumerate();
            let at =
                |j: usize| (whole + i + j).checked_sub(AROUND).and_then(|i| self.buffer.get(i));
            samples.filter_map(|(j, factor)| Some(factor * at(j)?)).sum()
        });
        (first as f32 + quarter as f32 / 4.0 + 1.0, sound)
    }
}
