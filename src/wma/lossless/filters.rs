//! The filters of WMA Lossless. Each one guesses a sample from the ones before.

use super::Channel;
use crate::bits::BitReader;
use crate::error::Result;

/// Reads how many bits a number up to `largest` has, and then the number.
fn read_up_to(bits: &mut BitReader, largest: u32) -> Result<u32> {
    bits.bits((largest + 1).next_power_of_two().ilog2())
}

/// A filter that does not change.
#[derive(Clone, Debug)]
pub(super) struct Fixed {
    weights: Vec<i32>,
    shift: u32,
    /// The last samples of each channel, the newest one first.
    before: Vec<Vec<i32>>,
}

impl Fixed {
    pub fn read(bits: &mut BitReader, channels: usize) -> Result<Self> {
        let count = bits.size(4)? + 1;
        let shift = bits.bits(4)?;
        let mut weights = Vec::with_capacity(count);
        for _ in 0..count {
            weights.push(bits.bits(shift)? as i32 + 1);
        }
        Ok(Fixed { weights, shift, before: vec![vec![0; count]; channels] })
    }

    pub fn undo(&mut self, channel: usize, samples: &mut [i32]) {
        let before = &mut self.before[channel];
        for sample in samples {
            let sum = before.iter().zip(&self.weights);
            let sum = sum.fold(0i32, |sum, (a, b)| sum.wrapping_add(a.wrapping_mul(*b)));
            *sample = sample.wrapping_add(sum >> self.shift);
            before.rotate_right(1);
            before[0] = *sample;
        }
    }
}

/// The last samples and how they change the weights, the newest one first.
#[derive(Clone, Debug, Default)]
struct Before {
    /// How many samples there are.
    count: usize,
    /// Both have room for more. The newest sample goes before the others, and when the room is
    /// used up, all of them move to the end.
    samples: Vec<i32>,
    changes: Vec<i16>,
    newest: usize,
    /// How many samples came since the start.
    added: usize,
}

const ROOM: usize = 4096;

impl Before {
    fn new(count: usize) -> Self {
        let all = count + ROOM;
        Before { count, samples: vec![0; all], changes: vec![0; all], newest: ROOM, added: 0 }
    }

    fn samples(&self) -> &[i32] {
        &self.samples[self.newest..][..self.count]
    }

    fn changes(&mut self) -> &mut [i16] {
        &mut self.changes[self.newest..][..self.count]
    }

    fn add(&mut self, sample: i32, change: i16) {
        if self.newest == 0 {
            self.samples.copy_within(..self.count, ROOM);
            self.changes.copy_within(..self.count, ROOM);
            self.newest = ROOM;
        }
        self.newest -= 1;
        self.added += 1;
        self.samples[self.newest] = sample;
        self.changes[self.newest] = change;
    }
}

/// Some filters, one after the other. Each one guesses what the next one left over.
#[derive(Clone, Debug, Default)]
pub(super) struct Cascade {
    filters: Vec<Filter>,
    /// How far a sample changes the weights.
    speed: i16,
    largest: i32,
    is_old: bool,
}

#[derive(Clone, Debug)]
struct Filter {
    weights: Vec<i16>,
    shift: u32,
    before: Before,
}

impl Cascade {
    /// `has_start` is whether the weights start with other values than 0. `is_old` is for files of
    /// the first encoders.
    pub fn read(bits: &mut BitReader, has_start: bool, is_old: bool, depth: u32) -> Result<Self> {
        let count = bits.size(3)? + 1;
        let mut filters = Vec::with_capacity(count);
        for _ in 0..count {
            let count = (bits.size(7)? + 1) * 8;
            filters.push(Filter { weights: vec![0; count], shift: 0, before: Before::new(count) });
        }
        for filter in &mut filters {
            filter.shift = bits.bits(4)?;
        }
        if has_start {
            for filter in &mut filters {
                let count = read_up_to(bits, filter.weights.len() as u32 - 1)? as usize + 1;
                let size = read_up_to(bits, filter.shift)? + 2;
                for weight in filter.weights.iter_mut().take(count) {
                    // The point is at the same place in all of them.
                    let start = (bits.signed(size)? as i64) << (filter.shift + 2);
                    *weight = (start >> size) as i16;
                }
            }
        }
        Ok(Cascade { filters, speed: 16, largest: (1 << (depth - 1)) - 1, is_old })
    }

    /// Sets how fast the filters learn. It is faster in the block where they start.
    pub fn set_speed(&mut self, is_fast: bool) {
        let speed = if is_fast { 16 } else { 8 };
        if speed == self.speed {
            return;
        }
        self.speed = speed;
        for filter in &mut self.filters {
            // The first encoders had a ring for the changes with room for twice as many. They always
            // went over its first half here, and so they missed some of the older changes.
            let count = filter.weights.len();
            let added = filter.before.added;
            let count = if self.is_old { (added + count - 1) % count + 1 } else { count };
            for change in &mut filter.before.changes()[..count] {
                *change = if is_fast { change.wrapping_mul(2) } else { *change / 2 };
            }
        }
    }

    pub fn undo(&mut self, samples: &mut [i32]) {
        for filter in self.filters.iter_mut().rev() {
            for sample in &mut *samples {
                *sample = filter.undo(*sample, self.speed, self.largest);
            }
        }
    }
}

impl Filter {
    fn undo(&mut self, difference: i32, speed: i16, largest: i32) -> i32 {
        let before = self.before.samples();
        let sum = before.iter().zip(&self.weights).fold(0i32, |sum, (&sample, &weight)| {
            sum.wrapping_add(sample.wrapping_mul(weight.into()))
        });
        let sum = sum.wrapping_add((1 << self.shift) >> 1);
        let sign = difference.signum() as i16;
        if sign != 0 {
            for (weight, change) in self.weights.iter_mut().zip(self.before.changes()) {
                *weight = weight.wrapping_add(change.wrapping_mul(sign));
            }
        }
        let sample = difference.wrapping_add(sum >> self.shift);
        self.before.add(sample.clamp(-largest - 1, largest), speed * sample.signum() as i16);
        // Older samples change the weights less.
        let count = self.weights.len();
        let changes = self.before.changes();
        changes[count / 16] >>= 2;
        changes[count / 8] >>= 1;
        sample
    }
}

/// A filter that guesses a sample from the last ones of all channels.
#[derive(Clone, Debug)]
pub(super) struct Together {
    /// For each channel, the weights of all samples before.
    weights: Vec<Vec<i16>>,
    /// For each channel, the weights of the samples at the same time in the channels before it.
    same_time: Vec<Vec<i16>>,
    shift: u32,
    before: Before,
    largest: i32,
}

impl Together {
    pub fn read(bits: &mut BitReader, channels: usize, depth: u32) -> Result<Self> {
        let count = (bits.size(4)? + 1) * 2 * channels;
        let shift = bits.bits(4)?;
        let mut weights = vec![vec![0; count]; channels];
        let mut same_time: Vec<Vec<i16>> = (0..channels).map(|i| vec![0; i]).collect();
        if bits.flag()? {
            let size = read_up_to(bits, shift)? + 2;
            for weight in weights.iter_mut().chain(&mut same_time).flatten() {
                *weight = bits.bits(size)? as i16;
            }
        }
        let largest = (1 << (depth - 1)) - 1;
        Ok(Together { weights, same_time, shift, before: Before::new(count), largest })
    }

    pub fn undo(&mut self, channels: &mut [Channel]) {
        let size = channels.first().map_or(0, |channel| channel.samples.len());
        let mut now = vec![0; channels.len()];
        for line in 0..size {
            for i in 0..channels.len() {
                let difference = channels[i].samples[line];
                now[i] = difference;
                if !channels[i].is_coded {
                    continue;
                }
                let before = self.before.samples().iter().zip(&self.weights[i]);
                let sum = before.chain(now.iter().zip(&self.same_time[i]));
                let sum = sum.fold(0i32, |sum, (&sample, &weight)| {
                    sum.wrapping_add(sample.wrapping_mul(weight.into()))
                });
                let guess = sum.wrapping_add((1 << self.shift) >> 1) >> self.shift;
                now[i] = difference.wrapping_add(guess);
                channels[i].samples[line] = now[i];
                let sign = difference.signum() as i16;
                if sign != 0 {
                    for (weight, change) in self.weights[i].iter_mut().zip(self.before.changes()) {
                        *weight = weight.wrapping_add(change.wrapping_mul(sign));
                    }
                    for (weight, now) in self.same_time[i].iter_mut().zip(&now) {
                        *weight = weight.wrapping_add(sign * now.signum() as i16);
                    }
                }
            }
            for &sample in now.iter().rev() {
                let kept = sample.clamp(-self.largest - 1, self.largest);
                self.before.add(kept, sample.signum() as i16);
            }
        }
    }
}
