//! What a frame says about its bands, and how the samples of the bands come from it.

use super::noise::Noise;
use crate::error::{DecodeError, Result};
use crate::mp2::filter::{Filter, History, BANDS};

/// How many samples each band has in a frame.
pub(super) const BAND_SAMPLES: usize = 36;

/// How many samples a channel has in a frame.
pub(super) const FRAME_SAMPLES: usize = BANDS * BAND_SAMPLES;

/// How the samples of a band are stored: -1 for noise, 0 for nothing, and up to 17 for more and more
/// steps.
pub(super) const KINDS: std::ops::RangeInclusive<i32> = -1..=17;

/// A band of a channel.
#[derive(Clone, Copy)]
pub(super) struct Band {
    pub kind: i32,
    /// How loud each third of the frame is. The last one is the base for the next frame.
    pub scales: [i32; 3],
    pub samples: [i32; BAND_SAMPLES],
}

/// All bands of a frame. They stay for the next one, which needs the scales.
#[derive(Clone)]
pub(super) struct Bands {
    pub channels: Vec<[Band; 2]>,
    /// Whether a band has the sum and the difference of the channels.
    pub is_joint: [bool; BANDS],
}

impl Bands {
    pub fn new() -> Self {
        let band = Band { kind: 0, scales: [0; 3], samples: [0; BAND_SAMPLES] };
        Bands { channels: vec![[band; 2]; BANDS], is_joint: [false; BANDS] }
    }

    /// The bands that have sound, for both channels.
    pub fn used(&mut self, count: usize) -> impl Iterator<Item = &mut Band> {
        self.channels[..count].iter_mut().flatten().filter(|band| band.kind != 0)
    }
}

/// Limits the kinds of samples to those that exist.
pub(super) fn check_kind(kind: i32) -> Result<i32> {
    if KINDS.contains(&kind) {
        Ok(kind)
    } else {
        Err(DecodeError::Invalid("a band of a Musepack frame has an unknown kind"))
    }
}

/// Turns the bands into sound.
pub(super) struct Synthesis {
    filter: Filter,
    histories: [History; 2],
    noise: Noise,
    /// The loudness for each scale.
    scales: Vec<f32>,
}

impl Synthesis {
    pub fn new() -> Self {
        Synthesis {
            filter: Filter::new(),
            histories: [History::new(), History::new()],
            noise: Noise::new(),
            // A scale is a step of 1.6 dB. Those above 128 stand for the ones below 0.
            scales: (0..256)
                .map(|scale| if scale > 128 { scale - 256 } else { scale })
                .map(|scale| (0.832_980_664_765_826_7f64.powi(scale - 1) / 32768.0) as f32)
                .collect(),
        }
    }

    /// Makes the samples of the first channels.
    pub fn run(&mut self, bands: &mut Bands, channels: usize) -> Vec<Vec<f32>> {
        let mut blocks = vec![[[0.0; BANDS]; BAND_SAMPLES]; 2];
        for (i, pair) in bands.channels.iter_mut().enumerate() {
            for (band, blocks) in pair.iter_mut().zip(&mut blocks) {
                if band.kind == -1 {
                    band.samples = std::array::from_fn(|_| self.noise.next());
                }
                if band.kind != 0 {
                    let step = step(band.kind);
                    let factors = band.scales.map(|scale| step * self.scales[scale as u8 as usize]);
                    for (j, (block, sample)) in blocks.iter_mut().zip(band.samples).enumerate() {
                        block[i] = factors[j / (BAND_SAMPLES / 3)] * sample as f32;
                    }
                }
            }
            if bands.is_joint[i] {
                let [first, second] = &mut blocks[..] else { unreachable!() };
                for (first, second) in first.iter_mut().zip(second) {
                    (first[i], second[i]) = (first[i] + second[i], first[i] - second[i]);
                }
            }
        }
        let channels = self.histories.iter_mut().zip(&blocks).take(channels);
        channels
            .map(|(history, blocks)| {
                let mut samples = Vec::with_capacity(FRAME_SAMPLES);
                for block in blocks {
                    self.filter.join(history, block, &mut samples);
                }
                samples
            })
            .collect()
    }
}

/// The size of a step between two samples, where the loudest one is 32768.
fn step(kind: i32) -> f32 {
    let steps = match kind {
        // The noise is the sum of four numbers, and goes up to 510.
        -1 => 1020.0 / 3f32.sqrt(),
        1..=4 => (2 * kind + 1) as f32,
        _ => ((1 << (kind - 1)) - 1) as f32,
    };
    65536.0 / steps
}
