//! Makes high frequencies from lower ones ("spectral extension").

use super::transform::BLOCK;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The settings of a block for all channels.
#[derive(Clone, Default)]
pub(super) struct Extension {
    /// The first line that is copied.
    source: usize,
    /// The first line that is made, which is also the end of the source.
    pub start: usize,
    end: usize,
    /// Which parts of 12 lines belong to the band before them.
    joined: [bool; 17],
    /// The sizes of the bands.
    bands: Vec<usize>,
}

/// The settings of a block for one channel.
#[derive(Clone, Default)]
pub(super) struct Shape {
    /// For each band: the factors for the copied lines and for noise.
    factors: Vec<(f32, f32)>,
}

impl Extension {
    /// Reads the settings. `last` are the ones from before in the same frame.
    pub fn read(bits: &mut BitReader, last: Option<&Extension>) -> Result<Self> {
        let source = bits.size(2)?;
        let start = match bits.size(3)? {
            code @ 0..=5 => code + 2,
            code => 2 * code - 3,
        };
        let end = match bits.size(3)? {
            code @ 0..=2 => code + 5,
            code => 2 * code + 3,
        };
        if start >= end || source >= start {
            return Err(DecodeError::Invalid("the spectral extension has no lines"));
        }
        let mut joined = [false; 17];
        if bits.flag()? {
            for joined in &mut joined[start + 1..end] {
                *joined = bits.flag()?;
            }
        } else {
            match last {
                Some(last) => joined = last.joined,
                None => [8, 10, 12, 14, 16].into_iter().for_each(|i| joined[i] = true),
            }
        }
        let bands = join_bands(&joined[start..end]);
        let line = |part: usize| 25 + 12 * part;
        Ok(Extension { source: line(source), start: line(start), end: line(end), joined, bands })
    }

    /// Makes the lines of a channel. `noise` gives random numbers from -1 to 1. `notch` makes the
    /// lines around places where the copy does not go on from its neighbor more quiet.
    pub fn run(
        &self,
        lines: &mut [f32; BLOCK],
        shape: &Shape,
        notch: Option<u32>,
        mut noise: impl FnMut() -> f32,
    ) {
        let mut from = self.source;
        let mut to = self.start;
        let mut seams = vec![self.start];
        for &size in &self.bands {
            // A band is only split if it is longer than the source.
            if from + size > self.start {
                from = self.source;
                seams.push(to);
            }
            for _ in 0..size {
                if from == self.start {
                    from = self.source;
                }
                lines[to] = lines[from];
                (from, to) = (from + 1, to + 1);
            }
        }
        seams.dedup();
        let mut levels = Vec::with_capacity(self.bands.len());
        let mut start = self.start;
        for &size in &self.bands {
            let sum: f32 = lines[start..start + size].iter().map(|line| line * line).sum();
            levels.push((sum / size as f32).sqrt());
            start += size;
        }
        if let Some(code) = notch {
            for seam in seams {
                for (i, distance) in (seam - 2..).zip([1, 2, 3, 2, 1]) {
                    lines[i] *= 2f32.powf((code + 1) as f32 * distance as f32 / -15.0);
                }
            }
        }
        let mut start = self.start;
        for ((&size, level), &(copied, random)) in self.bands.iter().zip(levels).zip(&shape.factors)
        {
            // Random numbers from -1 to 1 are more quiet than their largest value.
            let random = random * level * 3f32.sqrt();
            for line in &mut lines[start..start + size] {
                *line = *line * copied + noise() * random;
            }
            start += size;
        }
    }

    /// Reads how loud the bands of a channel are, and how much of each is noise.
    pub fn read_shape(&self, bits: &mut BitReader) -> Result<Shape> {
        let noise = bits.bits(5)? as f32 / 32.0;
        let shift = 3 * bits.bits(2)?;
        let mut start = self.start as f32;
        let mut factors = Vec::with_capacity(self.bands.len());
        for &size in &self.bands {
            let exponent = bits.bits(4)?;
            let mantissa = bits.bits(2)? as f32;
            let size = size as f32;
            let part = ((start + 0.5 * size) / self.end as f32 - noise).clamp(0.0, 1.0);
            let level = if exponent == 15 { mantissa / 4.0 } else { (mantissa + 4.0) / 8.0 };
            let level = 32.0 * level * 0.5f32.powi((exponent + shift) as i32);
            factors.push((level * (1.0 - part).sqrt(), level * part.sqrt()));
            start += size;
        }
        Ok(Shape { factors })
    }
}

/// The sizes of bands in lines. Each part has 12 lines, and can belong to the band before.
pub(super) fn join_bands(joined: &[bool]) -> Vec<usize> {
    let mut bands = Vec::with_capacity(joined.len());
    for &joined in joined {
        match bands.last_mut() {
            Some(last) if joined => *last += 12,
            _ => bands.push(12),
        }
    }
    bands
}
