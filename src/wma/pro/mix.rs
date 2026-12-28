//! Channels that have their lines as sums and differences of each other.

use super::RESERVED;
use crate::bits::BitReader;
use crate::error::Result;
use std::f64::consts::PI;

/// Channels that belong together in a block.
pub(crate) struct Group {
    members: Vec<usize>,
    /// How much of each stored channel is in each channel, for one channel after the other. It is
    /// empty if they are stored as they are.
    parts: Vec<f32>,
    /// The bands that are mixed.
    is_mixed: Vec<bool>,
    /// The gain for the bands that are not mixed.
    alone: f32,
}

impl Group {
    /// Reads how the channels of a block are mixed. `count` is the number of channels in the
    /// stream.
    pub fn read_all(
        bits: &mut BitReader,
        members: &[usize],
        count: usize,
        bands: usize,
    ) -> Result<Vec<Group>> {
        let mut groups = Vec::new();
        if count == 1 {
            return Ok(groups);
        }
        if bits.flag()? {
            return Err(RESERVED);
        }
        let mut left = members.to_vec();
        for _ in members {
            if left.is_empty() {
                break;
            }
            let mut members = Vec::new();
            if left.len() > 2 {
                let mut rest = Vec::new();
                for channel in left {
                    if bits.flag()? { &mut members } else { &mut rest }.push(channel);
                }
                left = rest;
            } else {
                std::mem::swap(&mut members, &mut left);
            }
            groups.push(Group::read(bits, members, count, bands)?);
        }
        Ok(groups)
    }

    fn read(bits: &mut BitReader, members: Vec<usize>, count: usize, bands: usize) -> Result<Self> {
        let mut parts = Vec::new();
        if members.len() == 2 {
            if !bits.flag()? {
                // A sum and a difference. With more than two channels in the stream, they are as
                // loud as the channels.
                let part = if count == 2 { 1.0 } else { 181.0 / 256.0 };
                parts = vec![part, -part, part, part];
            } else if bits.flag()? {
                return Err(RESERVED);
            }
        } else if members.len() > 2 && bits.flag()? {
            parts = if bits.flag()? {
                read_turns(bits, members.len())?
            } else {
                usual_parts(members.len())?
            };
        }
        let mut is_mixed = vec![true; bands];
        if !parts.is_empty() && !bits.flag()? {
            for is_mixed in &mut is_mixed {
                *is_mixed = bits.flag()?;
            }
        }
        let alone = if count == 2 { 181.0 / 128.0 } else { 1.0 };
        Ok(Group { members, parts, is_mixed, alone })
    }

    /// Turns the stored lines into the lines of the channels.
    pub fn mix(&self, lines: &mut [&mut [f32]], edges: &[usize]) {
        if self.parts.is_empty() {
            return;
        }
        let count = self.members.len();
        for (band, &is_mixed) in edges.windows(2).zip(&self.is_mixed) {
            for line in band[0]..band[1] {
                let mut stored = [0.0; 8];
                for (stored, &member) in stored.iter_mut().zip(&self.members) {
                    *stored = lines[member][line];
                }
                if is_mixed {
                    for (&member, parts) in self.members.iter().zip(self.parts.chunks(count)) {
                        let sum = stored.iter().zip(parts).map(|(stored, part)| stored * part);
                        lines[member][line] = sum.sum();
                    }
                } else if self.alone != 1.0 {
                    for (&member, stored) in self.members.iter().zip(stored) {
                        lines[member][line] = stored * self.alone;
                    }
                }
            }
        }
    }
}

/// The usual way to mix channels. The first stored channel is their sum, and each other one goes up
/// and down more often between them. The numbers are multiples of 1/256.
fn usual_parts(count: usize) -> Result<Vec<f32>> {
    if count > 6 {
        return Err(RESERVED);
    }
    let mut parts = Vec::with_capacity(count * count);
    for channel in 0..count {
        // The center is between left and right.
        let place = if count == 3 { [0, 2, 1][channel] } else { channel };
        for stored in 0..count {
            let angle = PI * stored as f64 * (place as f64 + 0.5) / count as f64;
            let size = if stored == 0 { 1.0 } else { 2.0 } / count as f64;
            parts.push(((256.0 * size.sqrt() * angle.cos()).round() / 256.0) as f32);
        }
    }
    Ok(parts)
}

/// Reads how to mix channels as angles: each pair of channels is turned by one of them.
fn read_turns(bits: &mut BitReader, count: usize) -> Result<Vec<f32>> {
    let mut angles = Vec::with_capacity(count * (count - 1) / 2);
    for _ in 0..count * (count - 1) / 2 {
        angles.push(bits.bits(6)? as f32 * std::f32::consts::PI / 64.0);
    }
    let mut parts = vec![0.0; count * count];
    for i in 0..count {
        parts[i * count + i] = if bits.flag()? { 1.0 } else { -1.0 };
    }
    let mut angles = angles.into_iter();
    for i in 1..count {
        for (j, angle) in (0..i).zip(&mut angles) {
            let (sin, cos) = angle.sin_cos();
            for k in 0..=i {
                let (a, b) = (parts[j * count + k], parts[i * count + k]);
                parts[j * count + k] = a * sin - b * cos;
                parts[i * count + k] = a * cos + b * sin;
            }
        }
    }
    Ok(parts)
}
