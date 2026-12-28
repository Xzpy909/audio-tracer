//! What follows from the settings of a WMA Professional stream.

use super::super::layout::Layout;
use super::super::Format;
use crate::error::{DecodeError, Result};

/// Where the critical bands of hearing end, in Hz. The last one has no end.
const CRITICAL_BANDS: [usize; 27] = [
    100, 200, 300, 400, 510, 630, 770, 920, 1080, 1270, 1480, 1720, 2000, 2320, 2700, 3150, 3700,
    4400, 5300, 6400, 7700, 9500, 12000, 15500, 20675, 28575, 41375,
];

/// What is the same in the whole stream.
#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub layout: Layout,
    /// From the largest block to the smallest one.
    pub sizes: Vec<Size>,
    /// The usual gain.
    pub gain: i32,
    /// The scale of all samples.
    pub scale: f32,
}

/// Blocks of one size.
#[derive(Clone, Debug)]
pub(crate) struct Size {
    /// Where the bands start and end.
    pub edges: Vec<usize>,
}

impl Settings {
    pub fn new(format: &Format) -> Result<Self> {
        let depth = format.extra(0, 2)?;
        if !(1..=32).contains(&depth) {
            return Err(DecodeError::Unsupported("these settings of WMA Professional"));
        }
        let layout = Layout::new(format, false)?;
        let size = |halves| Size::new(format.sample_rate as usize, layout.frame >> halves);
        Ok(Settings {
            sizes: (0..=layout.halves).map(size).collect(),
            gain: (90 * depth as i32) >> 4,
            scale: -2.0 / (1u64 << (depth - 1)) as f32,
            layout,
        })
    }
}

impl Size {
    fn new(rate: usize, size: usize) -> Self {
        let mut edges = vec![0];
        for end in CRITICAL_BANDS {
            let edge = (size * 2 * end / rate + 2) / 4 * 4;
            if edge >= size {
                break;
            }
            if edge > edges[edges.len() - 1] {
                edges.push(edge);
            }
        }
        edges.push(size);
        Size { edges }
    }
}
