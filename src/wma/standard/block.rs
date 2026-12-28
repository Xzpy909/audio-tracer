//! Reads the lines of a block.

use super::super::steps::{unpack, Coefficients, Step};
use super::noise::Noise;
use super::settings::Settings;
use super::tables::{COEFFICIENTS, GAIN_CODES, LINES, SCALE_CODES};
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};
use std::f64::consts::PI;

/// The codes that a stream needs.
#[derive(Clone, Debug)]
pub(crate) struct Books {
    scales: Codes<u16>,
    gains: Codes<u16>,
    /// For most channels, and for the difference of two channels.
    coefficients: [Codes<Step>; 2],
}

impl Books {
    pub fn new(class: usize) -> Self {
        Books {
            scales: Codes::new(unpack(&SCALE_CODES)),
            gains: Codes::new(unpack(&GAIN_CODES)),
            coefficients: COEFFICIENTS[class].each_ref().map(Coefficients::codes),
        }
    }
}

/// A channel of a block.
#[derive(Clone, Debug)]
pub(crate) struct Channel {
    /// Whether the block has anything for it.
    pub is_coded: bool,
    pub lines: Vec<f32>,
    /// The loudness of all lines.
    gain: f32,
    /// The bands that are only noise: which one, and how loud it is.
    noise: Vec<(usize, f32)>,
    /// How loud each line is compared to the loudest one, and in which size of a block this was.
    /// Blocks after it can use it too.
    weights: Vec<f32>,
    weights_size: usize,
}

impl Channel {
    pub fn new(frame: usize) -> Self {
        Channel {
            is_coded: false,
            lines: vec![0.0; frame],
            gain: 0.0,
            noise: Vec::new(),
            weights: vec![1.0; frame],
            weights_size: 0,
        }
    }
}

/// Reads what the coded channels have in a block. There is at least one.
pub(crate) fn read(
    bits: &mut BitReader,
    settings: &Settings,
    books: &Books,
    size: usize,
    is_joint: bool,
    channels: &mut [Channel],
) -> Result<()> {
    let bands = &settings.sizes[size];
    let mut gain = 1;
    loop {
        let more = bits.bits(7)?;
        gain += more;
        if more < 127 {
            break;
        }
    }
    let level_bits = match gain {
        ..15 => 13,
        15..32 => 12,
        32..40 => 11,
        40..45 => 10,
        _ => 9,
    };
    let coded: Vec<usize> = (0..channels.len()).filter(|&i| channels[i].is_coded).collect();
    for &i in &coded {
        let channel = &mut channels[i];
        channel.gain = 10f32.powf(gain as f32 / 20.0);
        channel.noise.clear();
        for band in 0..bands.noise.len() {
            if bits.flag()? {
                channel.noise.push((band, 0.0));
            }
        }
    }
    for &i in &coded {
        let mut last = None;
        for (_, gain) in &mut channels[i].noise {
            let now = match last {
                None => bits.bits(7)? as i32 - 19,
                Some(last) => last + i32::from(books.gains.read(bits)?) - 18,
            };
            last = Some(now);
            *gain = 10f32.powf(now as f32 / 20.0);
        }
    }
    let is_new = size == 0 || bits.flag()?;
    if is_new {
        for channel in channels.iter_mut() {
            if channel.is_coded {
                channel.weights_size = size;
                if settings.has_scales {
                    channel.read_scales(bits, settings, books, size)?;
                } else {
                    channel.read_filter(bits, settings, size)?;
                }
            } else if !settings.has_scales {
                channel.weights_size = size;
                channel.weights.fill(1.0);
            }
        }
    }
    for &i in &coded {
        let codes = &books.coefficients[usize::from(is_joint && i == 1)];
        channels[i].read_lines(bits, settings, codes, size, level_bits)?;
        if settings.is_version_1 && channels.len() == 2 {
            // Each channel ends with a whole byte.
            bits.skip(bits.position().wrapping_neg() % 8)?;
        }
    }
    Ok(())
}

impl Channel {
    /// Reads the weights as one step for each band.
    fn read_scales(
        &mut self,
        bits: &mut BitReader,
        settings: &Settings,
        books: &Books,
        size: usize,
    ) -> Result<()> {
        let edges = &settings.sizes[size].edges;
        let mut scales = [0; 32];
        let scales = &mut scales[..edges.len() - 1];
        let mut last = 36;
        let mut rest = &mut scales[..];
        if settings.is_version_1 {
            last = bits.bits(5)? as i32 + 10;
            rest[0] = last;
            rest = &mut rest[1..];
        }
        for scale in rest {
            last += i32::from(books.scales.read(bits)?) - 60;
            *scale = last;
        }
        let largest = scales.iter().copied().max().unwrap_or(0);
        for (scale, band) in scales.iter().zip(edges.windows(2)) {
            let weight = 10f32.powf((scale - largest) as f32 / 16.0);
            self.weights[band[0]..band[1]].fill(weight);
        }
        Ok(())
    }

    /// Reads the weights as a filter. It has pairs of lines in its spectrum, and is loud where they
    /// are close to each other.
    fn read_filter(
        &mut self,
        bits: &mut BitReader,
        settings: &Settings,
        size: usize,
    ) -> Result<()> {
        let mut lines = [0.0; 10];
        for (i, line) in lines.iter_mut().enumerate() {
            *line = LINES[i][bits.size([3, 4, 4, 4, 4, 4, 4, 4, 3, 3][i])?];
        }
        let size = settings.frame >> size;
        let step = PI / if settings.filter_fits { size } else { settings.frame } as f64;
        let mut largest = 0.0f32;
        for (i, weight) in self.weights[..size].iter_mut().enumerate() {
            let place = 2.0 * (i as f64 * step).cos();
            let (mut even, mut odd) = (2.0 + place, 2.0 - place);
            for pair in lines.chunks_exact(2) {
                even *= (place + f64::from(pair[0])).powi(2);
                odd *= (place + f64::from(pair[1])).powi(2);
            }
            // The most that fits is far above all real filters.
            *weight = ((even + odd) / 4.0).max(1e-20).powf(-0.25) as f32;
            largest = largest.max(*weight);
        }
        self.weights[..size].iter_mut().for_each(|weight| *weight /= largest);
        Ok(())
    }

    /// Reads the levels of the lines that are not noise.
    fn read_lines(
        &mut self,
        bits: &mut BitReader,
        settings: &Settings,
        codes: &Codes<Step>,
        size: usize,
        level_bits: u32,
    ) -> Result<()> {
        let bands = &settings.sizes[size];
        self.lines[..settings.frame >> size].fill(0.0);
        let noise = self.noise.iter().map(|&(band, _)| bands.noise[band].clone());
        // The lines between the bands of noise
        let mut from = bands.coded.start;
        let mut parts = Vec::with_capacity(self.noise.len() + 1);
        for band in noise.chain(std::iter::once(bands.coded.end..bands.coded.end)) {
            if band.start > from {
                parts.push(from..band.start);
            }
            from = band.end;
        }
        let mut parts = parts.into_iter();
        let mut part = parts.next().unwrap_or(0..0);
        // Goes over some lines
        let mut go = |count: usize| {
            let mut left = count;
            while left >= part.len() {
                left -= part.len();
                part = parts.next()?;
            }
            part.start += left;
            Some(part.start)
        };
        let mut next = go(0);
        while let Some(line) = next {
            let (zeros, level) = match codes.read(bits)? {
                Step::End => return Ok(()),
                Step::Direct => {
                    let level = bits.bits(level_bits)?;
                    (bits.size(settings.frame.ilog2())?, level as f32)
                }
                Step::Level { zeros, level } => (zeros.into(), level.into()),
            };
            let is_positive = bits.flag()?;
            let line = if zeros > 0 { go(zeros) } else { Some(line) };
            let Some(line) = line else {
                return Err(DecodeError::Invalid("a block of WMA has too many lines"));
            };
            self.lines[line] = if is_positive { level } else { -level };
            next = go(1);
        }
        Ok(())
    }

    /// Makes the lines as loud as they should be, and adds the noise.
    pub fn fill(&mut self, settings: &Settings, size: usize, noise: &mut Noise) -> Result<()> {
        let bands = &settings.sizes[size];
        let count = settings.frame >> size;
        if !self.is_coded {
            self.lines[..count].fill(0.0);
            return Ok(());
        }
        let scale = match settings.is_version_1 {
            true => (2.0 / count as f32).sqrt(),
            false => 2.0 / count as f32,
        } / -32768.0;
        // The weights can be from a block with another size.
        let (weights, last) = (&self.weights, self.weights_size);
        let weight = |line: usize| weights[line << size >> last];
        let gain = self.gain * scale;
        let lines = &mut self.lines[..count];
        if settings.has_noise {
            let part = if settings.has_scales { 0.02 } else { 0.04 };
            let coded = &bands.coded;
            let power = |band: usize| {
                let band = bands.noise[band].clone();
                let count = band.len().max(1) as f64;
                band.map(|line| f64::from(weight(line)).powi(2)).sum::<f64>() / count
            };
            let last = self.noise.last().map_or(1.0, |&(band, _)| power(band));
            let mut quiet = self.noise.iter().map(|&(band, gain)| {
                let louder = (power(band) / last).sqrt() as f32;
                (bands.noise[band].clone(), louder * gain * scale)
            });
            let mut now = quiet.next();
            for (i, line) in lines.iter_mut().enumerate() {
                while now.as_ref().is_some_and(|(band, _)| band.end <= i) {
                    now = quiet.next();
                }
                *line = match &now {
                    Some((band, gain)) if band.start <= i => noise.next() * weight(i) * gain,
                    _ => {
                        let near = i.clamp(coded.start, coded.end - 1);
                        (*line + part * noise.next()) * weight(near) * gain
                    }
                };
            }
        } else {
            for (i, line) in lines.iter_mut().enumerate() {
                *line *= weight(i) * gain;
            }
        }
        // Damaged packets can have numbers that are far too large.
        if lines.iter().all(|line| line.abs() < 1e10) {
            Ok(())
        } else {
            Err(DecodeError::Invalid("a block of WMA is far too loud"))
        }
    }
}
