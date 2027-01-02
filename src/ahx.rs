//! AHX, the format of CRI for speech in games. It is MP2 whose frames are not filled up.
//!
//! The files also have the ending `.ahx` or `.adx`.
//!
//! ```no_run
//! let file = std::fs::read("whiplash.ahx")?;
//! let ahx = audio_tracer::ahx::AhxFile::new(&file)?;
//! for frame in ahx.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::mp2::{Layer, LayerDecoder};

/// An AHX file in memory. It has one channel.
#[derive(Clone, Debug)]
pub struct AhxFile<'a> {
    sample_rate: u32,
    length: u32,
    data: &'a [u8],
}

const NOT_AHX: DecodeError = DecodeError::Invalid("this is not AHX");

/// What each frame starts with.
const START: [u8; 4] = [0xff, 0xf5, 0xe0, 0xc0];

/// The samples of a frame.
const SAMPLES: usize = 1152;

impl<'a> AhxFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let field = |start, size| Order::Big.field(file, start, size).ok_or(NOT_AHX);
        let start = field(2, 2)? as usize + 4;
        if field(0, 2)? != 0x8000 || !matches!(field(4, 1)?, 0x10 | 0x11) || start < 20 {
            return Err(NOT_AHX);
        }
        if field(19, 1)? != 0 {
            return Err(DecodeError::Unsupported("encrypted AHX"));
        }
        if field(7, 1)? != 1 {
            return Err(DecodeError::Unsupported("AHX with more than one channel"));
        }
        let (sample_rate, length) = (field(8, 4)? as u32, field(12, 4)? as u32);
        if sample_rate == 0 {
            return Err(DecodeError::Invalid("the format of an AHX file is not possible"));
        }
        Ok(AhxFile { sample_rate, length, data: file.get(start..).unwrap_or(&[]) })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// The number of samples that the file should have.
    pub fn length(&self) -> u32 {
        self.length
    }

    /// Decodes all samples. After a damaged frame, it goes on with the next.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let (rate, mut data, mut left) = (self.sample_rate, self.data, self.length as usize);
        let mut decoder = LayerDecoder::new(Layer::Two);
        std::iter::from_fn(move || {
            // There can be some bytes between the frames
            let start = data.windows(START.len()).position(|bytes| bytes == START)?;
            if left == 0 {
                return None;
            }
            data = &data[start..];
            let result = decoder.decode_start(data);
            data = &data[result.as_ref().map_or(START.len(), |&(_, size)| size)..];
            let count = left.min(SAMPLES);
            left -= count;
            Some(result.map(|(mut frame, _)| {
                frame.trim(0, count);
                // The frames say 22050 Hz, but the start of the file is right
                Frame::new(rate, frame.speakers(), frame.channels().to_vec())
            }))
        })
    }
}
