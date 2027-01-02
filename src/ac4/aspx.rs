//! Reads what makes the high bands from the low ones ("advanced spectral extension", A-SPX).

use super::spectrum::make_codes;
use super::tables;
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};
use std::sync::LazyLock;

/// The codes for the first band, for a difference to the band before and to the time before.
type CodeSet = [Codes<i16>; 3];

/// For steps of 1.5 and 3 dB, and for a level and a balance.
static SIGNAL: LazyLock<[[CodeSet; 2]; 2]> =
    LazyLock::new(|| tables::ASPX_SIGNAL.map(|sets| sets.map(make_set)));
static NOISE: LazyLock<[CodeSet; 2]> = LazyLock::new(|| tables::ASPX_NOISE.map(make_set));

fn make_set([first, band, time]: [&[tables::Code]; 3]) -> CodeSet {
    let steps = |codes: &[tables::Code]| make_codes(codes, (codes.len() as i32 - 1) / 2);
    [make_codes(first, 0), steps(band), steps(time)]
}

const INVALID: DecodeError = DecodeError::Invalid("the high bands of an AC-4 packet are damaged");

/// The settings, which only come in packets that need no other packet before.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    is_coarse: bool,
    start: usize,
    stop: usize,
    is_high: bool,
    /// The level of each band is measured, and not that of groups of bands.
    pub is_fine: bool,
    /// The source is made flat.
    pub is_flat: bool,
    /// The gains have a limit.
    pub has_limit: bool,
    noise_groups: u32,
    has_more_envelopes: bool,
    resolution: u32,
}

impl Config {
    pub fn read(bits: &mut BitReader) -> Result<Self> {
        Ok(Config {
            is_coarse: bits.flag()?,
            start: bits.size(3)?,
            stop: bits.size(2)?,
            is_high: bits.flag()?,
            is_fine: bits.flag()?,
            is_flat: bits.flag()?,
            has_limit: bits.flag()?,
            noise_groups: bits.bits(2)?,
            has_more_envelopes: bits.flag()?,
            resolution: bits.bits(2)?,
        })
    }
}

/// Some bands that are copied up.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub from: usize,
    pub count: usize,
}

/// How the high bands are put in groups. All lists have the edges of the groups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bands {
    /// The lowest band that could be made.
    pub base: usize,
    pub fine: Vec<usize>,
    pub coarse: Vec<usize>,
    pub noise: Vec<usize>,
    pub limits: Vec<usize>,
    pub patches: Vec<Patch>,
}

impl Bands {
    fn new(config: &Config, offset: usize, is_48: bool) -> Result<Self> {
        const LOW: [usize; 21] =
            [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30, 32, 35, 38, 42, 46];
        const HIGH: [usize; 23] = [
            18, 19, 20, 21, 22, 23, 24, 26, 28, 30, 32, 34, 36, 38, 40, 42, 44, 47, 50, 53, 56, 59,
            62,
        ];
        let all: &[usize] = if config.is_high { &HIGH } else { &LOW };
        let all = &all[2 * config.start..all.len() - 2 * config.stop];
        if offset + 1 >= all.len() {
            return Err(INVALID);
        }
        let fine = all[offset..].to_vec();
        let odd = (fine.len() - 1) % 2;
        // Every second edge, but always the first and the last
        let coarse: Vec<usize> = [fine[0]]
            .into_iter()
            .chain(fine.iter().enumerate().skip(1).filter(|(i, _)| i % 2 == odd).map(|(_, &x)| x))
            .collect();
        let (first, last) = (fine[0], fine[fine.len() - 1]);
        let octaves = (last as f32 / first as f32).log2();
        let count = ((config.noise_groups as f32 * octaves + 0.5) as usize).max(1);
        let mut noise = vec![first];
        let mut place = 0;
        for group in 0..count {
            place += (coarse.len() - 1 - place) / (count - group);
            noise.push(coarse[place]);
        }
        let patches = Self::patches(all, first, if is_48 { 43 } else { 46 }, config.is_high)?;
        let limits = Self::limits(&coarse, &patches);
        Ok(Bands { base: all[0], fine, coarse, noise, limits, patches })
    }

    /// Where the bands are copied from. `first` is the first band that is made.
    fn patches(all: &[usize], first: usize, goal: usize, is_high: bool) -> Result<Vec<Patch>> {
        let (base, end) = (all[0], all[all.len() - 1]);
        let low = if is_high { 4 } else { 2 };
        let mut group = match goal < end {
            true => all.partition_point(|&edge| edge < goal),
            false => all.len() - 1,
        };
        let mut patches: Vec<Patch> = Vec::new();
        let (mut middle, mut next) = (base, first);
        // It ends after a few rounds.
        for _ in 0..32 {
            let is_odd = |band: usize| (band + base) % 2;
            let fits = |&band: &usize| band + low + is_odd(band) <= base + middle;
            let band = all[..=group].iter().copied().rev().find(fits).ok_or(INVALID)?;
            let count = band.saturating_sub(next);
            if count > 0 {
                let from = (base - is_odd(band)).checked_sub(count).ok_or(INVALID)?;
                patches.push(Patch { from, count });
                (middle, next) = (band, band);
            } else {
                middle = first;
            }
            if all[group] < band + 3 {
                group = all.len() - 1;
            }
            if band == end {
                if patches.len() > 1 && patches.last().is_some_and(|last| last.count < 3) {
                    patches.pop();
                }
                return if patches.is_empty() { Err(INVALID) } else { Ok(patches) };
            }
        }
        Err(INVALID)
    }

    /// The groups with the same limit for the gains. There are about two for each octave.
    fn limits(coarse: &[usize], patches: &[Patch]) -> Vec<usize> {
        let mut edges = vec![coarse[0]];
        for patch in patches {
            edges.push(edges[edges.len() - 1] + patch.count);
        }
        let mut limits = coarse.to_vec();
        limits.extend(&edges[1..edges.len() - 1]);
        limits.sort();
        let mut i = 1;
        while i < limits.len() {
            let (low, high) = (limits[i - 1], limits[i]);
            if (high as f32 / low as f32).log2() >= 0.245 {
                i += 1;
            } else if high == low || !edges.contains(&high) {
                limits.remove(i);
            } else if edges.contains(&low) {
                i += 1;
            } else {
                limits.remove(i - 1);
            }
        }
        limits
    }
}

/// How the time of a packet is split up.
#[derive(Clone, Debug, Default)]
struct Times {
    /// The edges, in slots.
    signal: Vec<usize>,
    noise: Vec<usize>,
    is_fine: Vec<bool>,
    /// The envelope where something loud starts.
    start: Option<usize>,
    is_coarse: bool,
}

/// What a packet has for the high bands of a channel.
#[derive(Clone, Debug)]
pub struct Envelopes {
    pub config: Config,
    pub bands: Bands,
    /// The edges of the envelopes, in slots of this tool.
    pub times: Vec<usize>,
    pub noise_times: Vec<usize>,
    /// For each envelope: if it has fine bands, and the levels.
    pub is_fine: Vec<bool>,
    pub signal: Vec<Vec<f32>>,
    pub noise: Vec<Vec<f32>>,
    pub start: Option<usize>,
    /// How much less tonal each group of noise gets.
    pub modes: Vec<u8>,
    /// The fine groups with a tone.
    pub tones: Vec<bool>,
    /// The slots where only the lines of the packet count.
    pub replaced: Vec<bool>,
}

/// What is needed from the packet before, for each channel.
#[derive(Clone, Debug, Default)]
struct Before {
    /// The end of the last envelope, in slots after the packet.
    over: usize,
    signal: Vec<i32>,
    is_fine: bool,
    noise: Vec<i32>,
}

/// Reads one or two channels.
#[derive(Clone, Debug, Default)]
pub struct Reader {
    offset: Option<usize>,
    before: [Before; 2],
}

/// The size of a packet.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    /// The slots of this tool.
    pub slots: usize,
    pub is_48: bool,
    /// It needs no packet before.
    pub is_start: bool,
}

impl Times {
    fn read(
        config: &Config,
        size: Size,
        before: &mut Before,
        bits: &mut BitReader,
    ) -> Result<Self> {
        let slots = size.slots;
        let width = if slots > 8 { 2 } else { 1 };
        let (from_var, to_var) = match bits.flag()? {
            false => (false, false),
            true if !bits.flag()? => (false, true),
            true => (true, bits.flag()?),
        };
        let mut times = Times { is_coarse: config.is_coarse, ..Times::default() };
        let count;
        if !from_var && !to_var {
            let more = bits.bits(1 + u32::from(config.has_more_envelopes))?;
            if more == 3 {
                return Err(INVALID);
            }
            count = 1 << more;
            times.is_coarse &= count > 1;
            let edges = |count: usize| -> Vec<usize> {
                match (slots, count) {
                    (6, 4) => vec![0, 2, 3, 4, 6],
                    _ => (0..=count).map(|i| (slots * i).div_ceil(count)).collect(),
                }
            };
            times.signal = edges(count);
            times.noise = edges(count.min(2));
            times.is_fine = vec![config.resolution == 0 && bits.flag()?; count];
            before.over = 0;
        } else {
            let read_steps = |bits: &mut BitReader| -> Result<Vec<usize>> {
                let count = bits.size(width)?;
                (0..count).map(|_| Ok(2 * bits.size(width)? + 2)).collect()
            };
            let (mut start, mut left) = (0, Vec::new());
            if from_var {
                start = if size.is_start { bits.size(2)? } else { before.over };
                left = read_steps(bits)?;
            }
            let (mut over, mut right) = (0, Vec::new());
            if to_var {
                over = bits.size(2)?;
                right = read_steps(bits)?;
            }
            count = left.len() + right.len() + 1;
            let mut signal = vec![start];
            for step in left {
                start += step;
                signal.push(start);
            }
            let mut end = slots + over;
            let mut after = vec![end];
            for step in right {
                end = end.checked_sub(step).ok_or(INVALID)?;
                after.push(end);
            }
            signal.extend(after.into_iter().rev());
            if count > 5 || signal.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(INVALID);
            }
            let size = (count + 2).next_power_of_two().ilog2();
            times.start = bits.size(size)?.checked_sub(1);
            if times.start.is_some_and(|start| start > count) {
                return Err(INVALID);
            }
            times.noise = vec![signal[0], signal[count]];
            if count > 1 {
                let middle = match (times.start, to_var) {
                    (None, false) => 1,
                    (None, true) | (Some(_), false) => count - 1,
                    (Some(start), true) => start.clamp(1, count - 1),
                };
                times.noise.insert(1, signal[middle]);
            }
            times.signal = signal;
            if config.resolution == 0 {
                times.is_fine = (0..count).map(|_| bits.flag()).collect::<Result<_>>()?;
            }
            before.over = over;
        }
        match config.resolution {
            0 => {}
            1 => times.is_fine = vec![false; count],
            2 => {
                let limit = slots as f32 / 6.0 + 3.25;
                let long = |i: usize| (times.signal[i + 1] - times.signal[i]) as f32 > limit;
                let is_before = |i| slots > 8 && times.start.is_some_and(|start| i < start);
                times.is_fine = (0..count).map(|i| is_before(i) || long(i)).collect();
            }
            _ => times.is_fine = vec![true; count],
        }
        Ok(times)
    }
}

fn read_flags(count: usize, bits: &mut BitReader) -> Result<Vec<bool>> {
    (0..count).map(|_| bits.flag()).collect()
}

/// Reads the flags if there are some.
fn read_option(has: bool, count: usize, bits: &mut BitReader) -> Result<Vec<bool>> {
    if has {
        read_flags(count, bits)
    } else {
        Ok(vec![false; count])
    }
}

/// Reads the values of a time. `before` has the ones of the time before for the same bands.
fn read_values(
    codes: &CodeSet,
    step: i32,
    is_time: bool,
    before: &[i32],
    bits: &mut BitReader,
) -> Result<Vec<i32>> {
    let mut values = Vec::with_capacity(before.len());
    for (i, &before) in before.iter().enumerate() {
        let (base, codes) = match is_time {
            true => (before, &codes[2]),
            false if i == 0 => (0, &codes[0]),
            false => (values[i - 1], &codes[1]),
        };
        let value = base + step * i32::from(codes.read(bits)?);
        if value.abs() > 80 {
            return Err(INVALID);
        }
        values.push(value);
    }
    Ok(values)
}

impl Reader {
    /// Reads the envelopes for one or two channels.
    pub fn read(
        &mut self,
        config: &Config,
        size: Size,
        channels: usize,
        bits: &mut BitReader,
    ) -> Result<Vec<Envelopes>> {
        let is_pair = channels == 2;
        if size.is_start {
            self.offset = Some(bits.size(3)?);
        }
        let offset = self.offset.ok_or(INVALID)?;
        let bands = Bands::new(config, offset, size.is_48)?;
        let first = Times::read(config, size, &mut self.before[0], bits)?;
        let has_balance = is_pair && bits.flag()?;
        let mut times = vec![first];
        if has_balance {
            times.push(times[0].clone());
            self.before[1].over = self.before[0].over;
        } else if is_pair {
            times.push(Times::read(config, size, &mut self.before[1], bits)?);
        }
        let mut directions = Vec::new();
        for times in &times {
            let signal = read_flags(times.signal.len() - 1, bits)?;
            directions.push((signal, read_flags(times.noise.len() - 1, bits)?));
        }
        let mut modes: Vec<Vec<u8>> = Vec::new();
        for channel in 0..channels {
            if channel == 1 && has_balance {
                modes.push(modes[0].clone());
            } else {
                let read = |_| Ok(bits.bits(2)? as u8);
                modes.push((1..bands.noise.len()).map(read).collect::<Result<_>>()?);
            }
        }
        let fine = bands.fine.len() - 1;
        let mut tones = Vec::new();
        for _ in 0..channels {
            let has = bits.flag()?;
            tones.push(read_option(has, fine, bits)?);
        }
        // Where the packet also has lines. They are added in any case.
        let has_added = bits.flag()?;
        for _ in 0..channels {
            let has = has_added && (!is_pair || bits.flag()?);
            read_option(has, fine, bits)?;
        }
        let mut replaced = vec![vec![false; size.slots]; channels];
        if bits.flag()? {
            if is_pair && !bits.flag()? {
                let has = [bits.flag()?, bits.flag()?];
                for (replaced, has) in replaced.iter_mut().zip(has) {
                    *replaced = read_option(has, size.slots, bits)?;
                }
            } else {
                let slots = read_flags(size.slots, bits)?;
                replaced.fill(slots);
            }
        }
        // All signals come before the noise.
        let mut signals = Vec::new();
        for (channel, times) in times.iter().enumerate() {
            let is_balance = channel == 1 && has_balance;
            let codes = &SIGNAL[usize::from(times.is_coarse)][usize::from(is_balance)];
            let before = &mut self.before[channel];
            let mut envelopes: Vec<Vec<i32>> = Vec::new();
            for (&is_fine, &is_time) in times.is_fine.iter().zip(&directions[channel].0) {
                let (now, old) = match (is_fine, before.is_fine) {
                    (true, old) => (&bands.fine, if old { &bands.fine } else { &bands.coarse }),
                    (false, old) => (&bands.coarse, if old { &bands.fine } else { &bands.coarse }),
                };
                // The group before with the start of this one
                let base: Vec<i32> = now[..now.len() - 1]
                    .iter()
                    .map(|&start| {
                        let group = old.partition_point(|&edge| edge <= start) - 1;
                        before.signal.get(group).copied().unwrap_or(0)
                    })
                    .collect();
                let step = 1 + i32::from(is_balance);
                let values = read_values(codes, step, is_time, &base, bits)?;
                before.signal.clone_from(&values);
                before.is_fine = is_fine;
                envelopes.push(values);
            }
            signals.push(envelopes);
        }
        let mut noises = Vec::new();
        for channel in 0..channels {
            let is_balance = channel == 1 && has_balance;
            let codes = &NOISE[usize::from(is_balance)];
            let before = &mut self.before[channel].noise;
            before.resize(bands.noise.len() - 1, 0);
            let mut envelopes: Vec<Vec<i32>> = Vec::new();
            for &is_time in &directions[channel].1 {
                let step = 1 + i32::from(is_balance);
                *before = read_values(codes, step, is_time, before, bits)?;
                envelopes.push(before.clone());
            }
            noises.push(envelopes);
        }
        let scale = if times[0].is_coarse { 1.0 } else { 0.5 };
        let (signals, noises) = if has_balance {
            let signal = |level: i32, balance: i32| {
                split(64.0, level as f32 * scale, balance as f32 * scale)
            };
            let noise = |level: i32, balance: i32| split(64.0, -(level as f32), balance as f32);
            (pairs(&signals, signal), pairs(&noises, noise))
        } else {
            let signals = signals.iter().zip(&times).map(|(envelopes, times)| {
                let scale = if times.is_coarse { 1.0 } else { 0.5 };
                map(envelopes, |value| 64.0 * (value as f32 * scale).exp2())
            });
            let noises =
                noises.iter().map(|envelopes| map(envelopes, |value| (6.0 - value as f32).exp2()));
            (signals.collect(), noises.collect())
        };
        let parts = signals.into_iter().zip(noises).zip(times);
        let flags = modes.into_iter().zip(tones).zip(replaced);
        Ok(parts
            .zip(flags)
            .map(|(((signal, noise), times), ((modes, tones), replaced))| Envelopes {
                config: config.clone(),
                bands: bands.clone(),
                times: times.signal,
                noise_times: times.noise,
                is_fine: times.is_fine,
                signal,
                noise,
                start: times.start,
                modes,
                tones,
                replaced,
            })
            .collect())
    }
}

fn map(envelopes: &[Vec<i32>], to: impl Fn(i32) -> f32) -> Vec<Vec<f32>> {
    envelopes.iter().map(|values| values.iter().map(|&value| to(value)).collect()).collect()
}

/// The levels of two channels from their sum and their balance.
fn split(gain: f32, level: f32, balance: f32) -> (f32, f32) {
    let sum = 2.0 * gain * level.exp2();
    (sum / (1.0 + (12.0 - balance).exp2()), sum / (1.0 + (balance - 12.0).exp2()))
}

fn pairs(values: &[Vec<Vec<i32>>], to: impl Fn(i32, i32) -> (f32, f32)) -> Vec<Vec<Vec<f32>>> {
    let both = || values[0].iter().zip(&values[1]);
    let pair = |x: &[i32], y: &[i32]| x.iter().zip(y).map(|(&x, &y)| to(x, y)).collect::<Vec<_>>();
    vec![
        both().map(|(x, y)| pair(x, y).iter().map(|levels| levels.0).collect()).collect(),
        both().map(|(x, y)| pair(x, y).iter().map(|levels| levels.1).collect()).collect(),
    ]
}
