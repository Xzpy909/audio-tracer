//! What follows from the settings of a WMA Standard stream.

use super::super::Format;
use super::tables::{CRITICAL_BANDS, EDGES};
use crate::error::{DecodeError, Result};
use std::ops::Range;

/// What is the same in the whole stream.
#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub is_version_1: bool,
    /// Whether the curve of a block has a step for each band. If not, it is a filter.
    pub has_scales: bool,
    /// Whether frames can go on in the next packet.
    pub has_reservoir: bool,
    /// Whether the filter has a value for each line of the block, also in short blocks.
    pub filter_fits: bool,
    pub has_noise: bool,
    /// Which codes the coefficients have.
    pub class: usize,
    /// The samples of a frame.
    pub frame: usize,
    /// From the largest block, which is as long as the frame, to the smallest one.
    pub sizes: Vec<Size>,
    /// How many bits the size of a block has.
    pub size_bits: u32,
    /// How many bits a packet has to say where its first own frame is.
    pub carried_bits: u32,
}

/// Blocks of one size.
#[derive(Clone, Debug)]
pub(crate) struct Size {
    /// The lines that can have a value.
    pub coded: Range<usize>,
    /// Where the bands start and end.
    pub edges: Vec<usize>,
    /// The bands that can be only noise.
    pub noise: Vec<Range<usize>>,
}

fn edges(is_version_1: bool, sample_rate: usize, size: usize) -> Vec<usize> {
    let mut edges = vec![0];
    if is_version_1 {
        // Bands can be empty here.
        for end in CRITICAL_BANDS {
            let edge = ((end as usize * 2 * size + sample_rate / 2) / sample_rate).min(size);
            edges.push(edge);
            if edge == size {
                break;
            }
        }
        return edges;
    }
    let row = [44100, 32000, 22050].iter().position(|&rate| sample_rate >= rate);
    let column = [128, 256, 512].iter().position(|&with| with == size);
    if let (Some(row), Some(column)) = (row, column) {
        return EDGES[row][column].to_vec();
    }
    for end in CRITICAL_BANDS {
        // Rounded to a multiple of 4
        let edge = (end as usize * 2 * size / sample_rate + 2) / 4 * 4;
        if edge >= size {
            break;
        }
        if edge > edges[edges.len() - 1] {
            edges.push(edge);
        }
    }
    edges.push(size);
    edges
}

/// From which part of the lines on bands can be only noise. Without a result, no band can.
fn noise_start(is_version_1: bool, sample_rate: usize, bits: f32, joint_bits: f32) -> Option<f32> {
    let is_usual = [44100, 22050, 16000, 11025, 8000].contains(&sample_rate);
    let rate = if is_version_1 && !is_usual { 0 } else { sample_rate };
    match rate {
        44100.. => (joint_bits < 0.61).then_some(0.4),
        22050.. if joint_bits >= 1.16 => None,
        22050.. => Some(if joint_bits < 0.72 { 0.6 } else { 0.7 }),
        16000.. => Some(if bits > 0.5 { 0.5 } else { 0.3 }),
        11025.. => Some(0.7),
        8000.. if bits > 0.75 => None,
        8000.. => Some(if bits <= 0.625 { 0.5 } else { 0.65 }),
        _ if bits >= 0.8 => Some(0.75),
        _ => Some(if bits >= 0.6 { 0.6 } else { 0.5 }),
    }
}

impl Settings {
    pub fn new(format: &Format) -> Result<Self> {
        let is_version_1 = format.code == 0x160;
        let flags = format.extra(if is_version_1 { 2 } else { 4 }, 2)?;
        let (rate, channels) = (format.sample_rate as usize, format.channels);
        if channels > 2 || rate > 50000 || format.bytes_per_second == 0 {
            return Err(DecodeError::Unsupported("these settings of WMA Standard"));
        }
        let has_reservoir = flags & 2 != 0;
        // Damaged files can have numbers that need more than 32 bits.
        let bit_rate = u64::from(format.bytes_per_second) * 8;
        let frame = match rate {
            ..=16000 => 512,
            16001..=22050 => 1024,
            22051..=32000 if is_version_1 => 1024,
            _ => 2048,
        };
        let count: usize = if has_reservoir && flags & 4 != 0 {
            let is_high = format.bytes_per_second as usize / channels >= 4000;
            let count = if is_high { 8 } else { 2 } << (flags >> 3 & 3);
            count.min(frame / 128)
        } else {
            1
        };
        // For each sample, and for each two samples of a pair as if they had less to say
        let bits = bit_rate as f32 / (channels * rate) as f32;
        let joint_bits = if channels == 2 { bits * 1.6 } else { bits };
        let noise = noise_start(is_version_1, rate, bits, joint_bits);
        let sizes =
            (0..=count.ilog2()).map(|i| Size::new(is_version_1, rate, frame, frame >> i, noise));
        let frame_bits = frame as u64 * bit_rate / (rate * channels) as u64;
        let frame_bytes = frame_bits.div_ceil(8).max(1);
        Ok(Settings {
            is_version_1,
            has_scales: flags & 1 != 0,
            has_reservoir,
            filter_fits: flags & 0x20 != 0,
            has_noise: noise.is_some(),
            class: match joint_bits {
                _ if rate < 32000 => 2,
                ..0.72 => 0,
                ..1.16 => 1,
                _ => 2,
            },
            frame,
            sizes: sizes.collect(),
            size_bits: if count > 1 { count.ilog2().ilog2() + 1 } else { 0 },
            carried_bits: frame_bytes.ilog2() + 5,
        })
    }
}

impl Size {
    fn new(is_version_1: bool, rate: usize, frame: usize, size: usize, noise: Option<f32>) -> Self {
        let start = if is_version_1 { 3 * size / frame } else { 0 };
        let end = (frame - frame * 9 / 100) * size / frame;
        let edges = edges(is_version_1, rate, size);
        let mut bands = Vec::new();
        if let Some(part) = noise {
            let first = (size as f32 * part + 0.5) as usize;
            for band in edges.windows(2) {
                let (from, to) = (band[0].max(first), band[1].min(end));
                if to > from {
                    bands.push(from..to);
                }
            }
        }
        Size { coded: start..end, edges, noise: bands }
    }
}
