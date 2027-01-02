//! Files with the ADPCM of OKI and Dialogic, for phone machines. They end with `.vox`.
//!
//! ```no_run
//! let file = std::fs::read("calypso.vox")?;
//! let sound = audio_tracer::vox::VoxFile::new(&file, 8000)?;
//! for frame in sound.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::adpcm::{Decoder, Format};
use crate::error::Result;
use crate::frame::Speaker;
use crate::pcm::PcmFile;
use std::ops::Deref;

/// A VOX file in memory. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct VoxFile<'a>(PcmFile<'a>);

impl<'a> Deref for VoxFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> VoxFile<'a> {
    /// Such a file has nothing but the sound of one channel. Most have 8000 samples per second, and some
    /// have 6000.
    pub fn new(file: &'a [u8], sample_rate: u32) -> Result<Self> {
        let decoder = Decoder::new(Format::Oki, sample_rate, &[Speaker::FrontCenter])?;
        Ok(VoxFile(PcmFile::with_blocks(decoder, file, None)))
    }
}
