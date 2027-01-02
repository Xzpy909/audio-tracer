//! iLBC, a format for calls over the internet that bears lost packets well.
//!
//! [`IlbcFile`] is for `.lbc` files. Packets from other containers are decoded by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.lbc")?;
//! let ilbc = audio_tracer::ilbc::IlbcFile::new(&file)?;
//! for frame in ilbc.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod clear;
mod tables;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::{BlockDecoder, PcmFile};
use clear::{best, likeness, product, Clearer};
use std::ops::Deref;
use tables::*;

/// An `.lbc` file in memory, which has one channel with 8 kHz. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct IlbcFile<'a>(PcmFile<'a>);

impl<'a> Deref for IlbcFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> IlbcFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let (size, data) = if let Some(data) = file.strip_prefix(b"#!iLBC20\n") {
            (Size::Small, data)
        } else if let Some(data) = file.strip_prefix(b"#!iLBC30\n") {
            (Size::Large, data)
        } else {
            return Err(DecodeError::Invalid("this is not iLBC"));
        };
        Ok(IlbcFile(PcmFile::with_blocks(Decoder::new(size), data, None)))
    }
}

/// How large packets are. A stream only has one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Size {
    /// 38 bytes for 20 milliseconds.
    Small,
    /// 50 bytes for 30 milliseconds.
    Large,
}

impl Size {
    /// The one with this many bytes.
    pub fn from_bytes(bytes: usize) -> Option<Self> {
        match bytes {
            38 => Some(Size::Small),
            50 => Some(Size::Large),
            _ => None,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Size::Small => 38,
            Size::Large => 50,
        }
    }

    /// The samples of a packet.
    fn samples(self) -> usize {
        match self {
            Size::Small => 160,
            Size::Large => 240,
        }
    }

    /// The samples that are stored on their own, which all others start from.
    fn start_samples(self) -> usize {
        match self {
            Size::Small => 57,
            Size::Large => 58,
        }
    }

    /// How many bits each field has in the three parts of a packet, in the order of the fields.
    fn fields(self) -> Vec<[u32; 3]> {
        let (head, tail): (&[[u32; 3]], &[[u32; 3]]) = match self {
            Size::Small => (
                &[[6, 0, 0], [7, 0, 0], [7, 0, 0], [2, 0, 0], [1, 0, 0], [6, 0, 0]],
                &[
                    [6, 0, 1],
                    [0, 0, 7],
                    [0, 0, 7],
                    [2, 0, 3],
                    [1, 1, 2],
                    [0, 0, 3],
                    [7, 0, 1],
                    [0, 0, 7],
                    [0, 0, 7],
                    [0, 0, 8],
                    [0, 0, 8],
                    [0, 0, 8],
                    [1, 2, 2],
                    [1, 1, 2],
                    [0, 0, 3],
                    [1, 1, 3],
                    [0, 2, 2],
                    [0, 0, 3],
                ],
            ),
            Size::Large => (
                &[
                    [6, 0, 0],
                    [7, 0, 0],
                    [7, 0, 0],
                    [6, 0, 0],
                    [7, 0, 0],
                    [7, 0, 0],
                    [3, 0, 0],
                    [1, 0, 0],
                    [6, 0, 0],
                ],
                &[
                    [4, 2, 1],
                    [0, 0, 7],
                    [0, 0, 7],
                    [1, 1, 3],
                    [1, 1, 2],
                    [0, 0, 3],
                    [6, 1, 1],
                    [0, 0, 7],
                    [0, 0, 7],
                    [0, 7, 1],
                    [0, 0, 8],
                    [0, 0, 8],
                    [0, 7, 1],
                    [0, 0, 8],
                    [0, 0, 8],
                    [0, 7, 1],
                    [0, 0, 8],
                    [0, 0, 8],
                    [1, 2, 2],
                    [1, 2, 1],
                    [0, 0, 3],
                    [0, 2, 3],
                    [0, 2, 2],
                    [0, 0, 3],
                    [0, 1, 4],
                    [0, 1, 3],
                    [0, 0, 3],
                    [0, 1, 4],
                    [0, 1, 3],
                    [0, 0, 3],
                ],
            ),
        };
        let samples = vec![[0, 1, 2]; self.start_samples()];
        [head, &samples, tail].concat()
    }
}

/// The samples of a part, which has its own filter.
const PART: usize = 40;
/// The sound that a part can repeat.
const MEMORY: usize = 147;

/// The factors of a filter.
type Filter = [f32; 10];

/// Three copies of the sound before, and how loud each is.
#[derive(Clone, Copy, Debug, Default)]
struct Copies {
    places: [usize; 3],
    gains: [usize; 3],
}

impl Copies {
    fn new(places: &[usize], gains: &[usize]) -> Self {
        Copies {
            places: std::array::from_fn(|i| places[i]),
            gains: std::array::from_fn(|i| gains[i]),
        }
    }

    /// Makes `length` samples from the sound before, which ends right there.
    fn sound(&self, memory: &[f32], length: usize) -> Vec<f32> {
        let mut sound = vec![0.0; length];
        let mut gain = 1.0f32;
        let tables: [&[f32]; 3] = [&GAINS_1, &GAINS_2, &GAINS_3];
        for ((&place, &number), table) in self.places.iter().zip(&self.gains).zip(tables) {
            gain = table[number] * gain.abs().max(0.1);
            let copy = Self::copy(memory, length, place);
            sound.iter_mut().zip(copy).for_each(|(sample, copy)| *sample += gain * copy);
        }
        sound
    }

    fn copy(memory: &[f32], length: usize, place: usize) -> Vec<f32> {
        let whole = memory.len() - length + 1;
        // Only whole parts can repeat in less time than they take.
        let count = if length == PART { whole + length / 2 } else { whole };
        // The second half of the places has the same sound after a filter.
        let smooth;
        let (place, memory) = if place < count {
            (place, memory)
        } else {
            smooth = smoothed(memory);
            ((place - count).min(count - 1), &smooth[..])
        };
        if place < whole {
            return memory[whole - 1 - place..][..length].to_vec();
        }
        let back = place - whole + PART / 2;
        let once = &memory[memory.len() - back..];
        let mut copy: Vec<f32> = once.iter().chain(once).copied().take(length).collect();
        // The end of the first time goes over into the second one.
        for i in 0..5 {
            let share = 0.2 * i as f32;
            let before = memory[memory.len() - back - 5 + i];
            copy[back - 5 + i] = (1.0 - share) * once[back - 5 + i] + share * before;
        }
        copy
    }
}

fn smoothed(memory: &[f32]) -> Vec<f32> {
    let filter = |i: usize| {
        let factors = SMOOTH.iter().rev().enumerate();
        factors.filter_map(|(j, factor)| Some(factor * memory.get((i + j).checked_sub(3)?)?)).sum()
    };
    (0..memory.len()).map(filter).collect()
}

/// The samples that are stored on their own.
fn start_sound(numbers: &[usize], level: usize, filter: &Filter) -> Vec<f32> {
    let level = 10f32.powf(START_LEVELS[level]) / 4.5;
    let count = numbers.len();
    // The filter does not change how loud any frequency is, only when it comes. It goes on after the end,
    // which belongs to the start again.
    let mut input = vec![0.0; 10];
    input.extend(numbers.iter().rev().map(|&number| level * START_SAMPLES[number]));
    input.resize(10 + 2 * count, 0.0);
    let mut output = vec![0.0; 10 + 2 * count];
    for i in 10..output.len() {
        let mut value = input[i - 10];
        for (j, factor) in filter.iter().enumerate() {
            value += factor * (input[i + j - 9] - output[i - 1 - j]);
        }
        output[i] = value;
    }
    let (first, second) = output[10..].split_at(count);
    first.iter().zip(second).rev().map(|(first, second)| first + second).collect()
}

/// Turns the frequencies of a filter into its factors.
fn to_filter(lines: &[f32; 10]) -> Filter {
    let half = |first: usize| {
        let mut factors = [0.0f64; 11];
        factors[0] = 1.0;
        for line in lines[first..].iter().step_by(2) {
            let middle = -2.0 * f64::from(*line).cos();
            for i in (1..11).rev() {
                let before = if i > 1 { factors[i - 2] } else { 0.0 };
                factors[i] += middle * factors[i - 1] + before;
            }
        }
        factors
    };
    let (even, odd) = (half(0), half(1));
    std::array::from_fn(|i| (0.5 * (even[i + 1] + even[i] + odd[i + 1] - odd[i])) as f32)
}

/// Keeps the frequencies in order and apart.
fn repair(lines: &mut [f32; 10]) {
    const HALF: f32 = 0.0195;
    for _ in 0..2 {
        for i in 0..9 {
            if lines[i + 1] - lines[i] < 2.0 * HALF {
                if lines[i + 1] < lines[i] {
                    lines[i + 1] = lines[i] + HALF;
                    lines[i] = lines[i + 1] - HALF;
                } else {
                    lines[i] -= HALF;
                    lines[i + 1] += HALF;
                }
            }
            lines[i] = lines[i].clamp(0.01, std::f32::consts::PI);
        }
    }
}

/// What makes up lost packets.
#[derive(Clone, Debug)]
struct Loss {
    /// The sound of the last packet before its filter.
    sound: Vec<f32>,
    filter: Filter,
    /// After how many samples it repeats, and how clearly.
    lag: usize,
    clarity: f32,
    /// How many packets were lost since the last one.
    count: usize,
    random: u32,
}

impl Loss {
    /// Makes up the sound of a packet before its filter.
    fn conceal(&mut self) -> Vec<f32> {
        let length = self.sound.len();
        self.count += 1;
        if self.count == 1 {
            let near = self.lag.max(23) - 3..=self.lag.max(23) + 3;
            let size = (length - near.end()).min(60);
            let (before, now) = (&self.sound, &self.sound[length - size..]);
            let copy = |lag: usize| &before[(length - size).saturating_sub(lag)..][..size];
            self.lag = best(near.map(|lag| (lag, likeness(now, copy(lag)))), self.lag);
            let power = product(now, now);
            self.clarity = (likeness(now, copy(self.lag)) / power.max(1e-9)).sqrt();
        }
        let gain = match self.count * length {
            0..=320 => 1.0,
            321..=640 => 0.9,
            641..=960 => 0.7,
            961..=1280 => 0.5,
            _ => 0.0,
        };
        // The more it is like a voice, the more it repeats. The rest is noise.
        let voice = ((self.clarity.sqrt() - 0.4) / 0.3).clamp(0.0, 1.0);
        let lag = if self.lag < 80 { 2 * self.lag } else { self.lag };
        let mut noise = self.sound.clone();
        let mut sound = self.sound.clone();
        for i in 0..length {
            self.random = self.random.wrapping_mul(69069).wrapping_add(1) & 0x7fff_ffff;
            noise.push(noise[length + i - 50 - self.random as usize % 70]);
            let fade = 1.0 - 0.05 * (i / 80) as f32;
            let value = voice * sound[length + i - lag] + (1.0 - voice) * noise[length + i];
            sound.push(fade * gain * value);
        }
        let mut sound = sound.split_off(length);
        if product(&sound, &sound) < 900.0 * length as f32 {
            sound = noise.split_off(length);
        }
        self.sound.copy_from_slice(&sound);
        sound
    }
}

/// Decodes iLBC packets, which have one channel with 8000 samples per second.
#[derive(Clone, Debug)]
pub struct Decoder {
    size: Size,
    is_clearer: bool,
    fields: Vec<[u32; 3]>,
    lines: [f32; 10],
    /// The filters of the last packet.
    filters: Vec<Filter>,
    /// The last samples, with the newest first.
    last: [f32; 10],
    clearer: Clearer,
    loss: Loss,
    /// The last two samples before and after the filter against low sounds.
    low_cut: [f32; 4],
}

impl Decoder {
    /// For packets of this size.
    pub fn new(size: Size) -> Self {
        Decoder {
            size,
            is_clearer: true,
            fields: size.fields(),
            lines: MIDDLE,
            filters: vec![[0.0; 10]; size.samples() / PART],
            last: [0.0; 10],
            clearer: Clearer::new(),
            loss: Loss {
                sound: vec![0.0; size.samples()],
                filter: [0.0; 10],
                lag: 20,
                clarity: 0.0,
                count: 0,
                random: 777,
            },
            low_cut: [0.0; 4],
        }
    }

    /// Whether to make speech clearer, as the standard recommends. It is on at the start. The sound comes
    /// out 5 milliseconds later with it, or 10 in large packets.
    pub fn set_clearer(&mut self, is_on: bool) {
        self.is_clearer = is_on;
    }

    /// Always 8000 samples per second.
    pub fn sample_rate(&self) -> u32 {
        8000
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// The bytes of a packet.
    pub fn block(&self) -> usize {
        self.size.bytes()
    }

    /// Forgets the packets before. Call it after a jump to another place.
    pub fn reset(&mut self) {
        *self = Decoder { is_clearer: self.is_clearer, ..Decoder::new(self.size) };
    }

    /// Decodes a packet. Some say themselves that they were lost, and get the sound of
    /// [`conceal`](Self::conceal).
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        if packet.len() < self.block() {
            return Err(DecodeError::Invalid("an iLBC packet is cut off"));
        }
        let mut bits = BitReader::new(&packet[..self.block()]);
        let mut fields = vec![0; self.fields.len()];
        for class in 0..3 {
            for (value, sizes) in fields.iter_mut().zip(&self.fields) {
                *value = *value << sizes[class] | bits.size(sizes[class])?;
            }
        }
        let is_lost = bits.flag()?;
        let lines = self.size.samples() / 80 * 3 - 3;
        let (lines, rest) = fields.split_at(lines);
        // The place of the samples that are stored on their own.
        if is_lost || !(1..self.filters.len()).contains(&rest[0]) {
            return Ok(self.conceal());
        }
        let filters = self.read_filters(lines);
        let sound = self.read_sound(rest, &filters);
        Ok(self.finish(sound, filters, false))
    }

    /// Makes up the sound of a packet that is missing, from the one before.
    pub fn conceal(&mut self) -> Frame {
        let sound = self.loss.conceal();
        let filters = vec![self.loss.filter; self.filters.len()];
        self.finish(sound, filters, true)
    }

    fn read_filters(&mut self, numbers: &[usize]) -> Vec<Filter> {
        let mut sets = vec![self.lines];
        for numbers in numbers.chunks_exact(3) {
            let parts = [&LINES_1[numbers[0]][..], &LINES_2[numbers[1]], &LINES_3[numbers[2]]];
            let mut lines = [0.0; 10];
            lines.iter_mut().zip(parts.concat()).for_each(|(line, value)| *line = value);
            repair(&mut lines);
            sets.push(lines);
        }
        self.lines = sets[sets.len() - 1];
        // How much of a set and the one after it each part has.
        let shares: &[(usize, f32)] = match self.size {
            Size::Small => &[(0, 0.75), (0, 0.5), (0, 0.25), (0, 0.0)],
            Size::Large => {
                &[(0, 0.5), (1, 1.0), (1, 2.0 / 3.0), (1, 1.0 / 3.0), (1, 0.0), (1, 0.0)]
            }
        };
        let mix = |&(set, share): &(usize, f32)| {
            let (old, new) = (&sets[set], &sets[set + 1]);
            to_filter(&std::array::from_fn(|i| share * old[i] + (1.0 - share) * new[i]))
        };
        shares.iter().map(mix).collect()
    }

    /// Reads the sound before the filter.
    fn read_sound(&self, fields: &[usize], filters: &[Filter]) -> Vec<f32> {
        let count = self.size.start_samples();
        let (start, is_first, level) = (fields[0], fields[1] == 1, fields[2]);
        let (samples, fields) = fields[3..].split_at(count);
        // Two parts have the samples to start from, and some others before or after these.
        let begin = (start - 1) * PART;
        let end = begin + 2 * PART;
        let extra = 2 * PART - count;
        let mut sound = vec![0.0; self.size.samples()];
        let samples = start_sound(samples, level, &filters[start - 1]);
        let copies = Copies::new(&fields[..3], &fields[3..6]);
        // Sound before is made like the one after, but backwards.
        let mut memory = [vec![0.0; 85 - count], samples.clone()].concat();
        if is_first {
            let after = copies.sound(&memory, extra);
            sound[begin..end].copy_from_slice(&[samples, after].concat());
        } else {
            memory[85 - count..].reverse();
            let mut before = copies.sound(&memory, extra);
            before.reverse();
            sound[begin..end].copy_from_slice(&[before, samples].concat());
        }

        let (places, gains) = fields[6..].split_at((fields.len() - 6) / 2);
        let mut copies: Vec<Copies> =
            places.chunks(3).zip(gains.chunks(3)).map(|(a, b)| Copies::new(a, b)).collect();
        // The first ones have fewer bits, and leave out places that are rare.
        for place in &mut copies[0].places[1..] {
            *place += match *place {
                0..44 => 0,
                44..108 => 64,
                _ => 128,
            };
        }
        let mut copies = copies.iter();
        let mut go_on = |known: &[f32], length: usize| {
            let known = &known[known.len().saturating_sub(MEMORY)..];
            let mut sound = [&vec![0.0; MEMORY - known.len()], known].concat();
            while sound.len() < MEMORY + length {
                let part =
                    copies.next().map(|copies| copies.sound(&sound[sound.len() - MEMORY..], PART));
                sound.extend(part.unwrap_or_else(|| vec![0.0; PART]));
            }
            sound.split_off(MEMORY)
        };
        let after = go_on(&sound[begin..end], sound.len() - end);
        sound[end..].copy_from_slice(&after);
        let mut backwards = sound[begin..].to_vec();
        backwards.reverse();
        let mut before = go_on(&backwards, begin);
        before.reverse();
        sound[..begin].copy_from_slice(&before);
        sound
    }

    /// Applies the filters and all after them.
    fn finish(&mut self, mut sound: Vec<f32>, filters: Vec<Filter>, is_lost: bool) -> Frame {
        let was_lost = self.loss.count > usize::from(is_lost);
        if !is_lost {
            self.loss.sound.copy_from_slice(&sound);
            self.loss.filter = filters[filters.len() - 1];
            self.loss.count = 0;
        }
        let mut late = 0;
        let lag = if self.is_clearer {
            late = match self.size {
                Size::Small => 1,
                Size::Large => 2,
            };
            self.clearer.apply(self.size, &mut sound, was_lost)
        } else {
            let start = sound.len() - 80;
            let lags = 20..=start.min(120);
            best(lags.map(|lag| (lag, likeness(&sound[start..], &sound[start - lag..][..80]))), 20)
        };
        if !is_lost {
            self.loss.lag = lag;
        }
        let old = std::mem::replace(&mut self.filters, filters);
        let used = old[old.len() - late..].iter().chain(&self.filters);
        for (part, filter) in sound.chunks_exact_mut(PART).zip(used) {
            for sample in part {
                *sample -= filter.iter().zip(&self.last).map(|(a, b)| a * b).sum::<f32>();
                self.last.rotate_right(1);
                self.last[0] = *sample;
            }
        }
        // Damage can make it louder and louder.
        if !self.last.iter().all(|sample| sample.abs() < 1e9) {
            self.last = [0.0; 10];
            sound.fill(0.0);
        }
        for sample in &mut sound {
            let [x1, x2, y1, y2] = self.low_cut;
            let value = 0.939_805_8 * *sample - 1.8795834 * x1 + 0.939_805_8 * x2 + 1.9330735 * y1
                - 0.935_892 * y2;
            self.low_cut = [*sample, x1, value, y1];
            *sample = value / 32768.0;
        }
        Frame::new(8000, self.speakers(), vec![sound])
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        8000
    }

    fn speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn stored_speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn block(&self) -> usize {
        self.size.bytes()
    }

    fn samples_in(&self, size: usize) -> usize {
        size / self.size.bytes() * self.size.samples()
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}
