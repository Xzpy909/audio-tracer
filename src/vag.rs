//! VAG files with the ADPCM of the PlayStation. They end with `.vag`.
//!
//! ```no_run
//! let file = std::fs::read("calypso.vag")?;
//! let sound = audio_tracer::vag::VagFile::new(&file)?;
//! for frame in sound.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::adpcm::{Decoder, Format};
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::pcm::PcmFile;
use std::ops::Deref;

/// A VAG file in memory. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct VagFile<'a>(PcmFile<'a>);

impl<'a> Deref for VagFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> VagFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if !file.starts_with(b"VAGp") {
            return Err(DecodeError::Invalid("this is not a VAG file"));
        }
        let field = |start| Order::Big.field(file, start, 4);
        let (size, rate) = field(12).zip(field(16)).ok_or(CUT_OFF)?;
        if rate == 0 {
            return Err(DecodeError::Invalid("a VAG file has no sample rate"));
        }
        let data = file.get(48..).ok_or(CUT_OFF)?;
        let data = &data[..data.len().min(size as usize)];
        let decoder = Decoder::new(Format::PlayStation, rate as u32, &[Speaker::FrontCenter])?;
        Ok(VagFile(PcmFile::with_blocks(decoder, data, None)))
    }
}

const CUT_OFF: DecodeError = DecodeError::Invalid("the start of a VAG file is cut off");
