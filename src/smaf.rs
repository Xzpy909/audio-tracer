//! SMAF files with the ADPCM of Yamaha, for the ring tones of old mobile phones. They end with `.mmf`.
//!
//! ```no_run
//! let file = std::fs::read("calypso.mmf")?;
//! let sound = audio_tracer::smaf::SmafFile::new(&file)?;
//! for frame in sound.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::adpcm::{Decoder, Format};
use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::pcm::PcmFile;
use std::ops::Deref;

/// A SMAF file in memory. All that it can do is in [`PcmFile`].
///
/// It has the first recording of the file. Notes for a synthesizer are left out.
#[derive(Clone, Debug)]
pub struct SmafFile<'a>(PcmFile<'a>);

impl<'a> Deref for SmafFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> SmafFile<'a> {
    /// Looks for the sound in a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        const LAYOUT: Layout = Layout { order: Order::Big, name: 4, size: 4, counted: 0, align: 1 };
        if !file.starts_with(b"MMMD") {
            return Err(DecodeError::Invalid("this is not a SMAF file"));
        }
        let parts = file.get(8..).unwrap_or(&[]);
        // The last byte of a name is a number
        let mut tracks = LAYOUT.chunks(parts).filter(|part| part.name.starts_with(b"ATR"));
        let track =
            tracks.next().ok_or(DecodeError::Unsupported("a SMAF file without a recording"))?;
        let &[_, _, format, size, _, _, ref parts @ ..] = track.data else {
            return Err(DecodeError::Invalid("the start of a SMAF file is cut off"));
        };
        // Only this kind is known, with 4 bits
        if format >> 4 & 7 != 1 || size >> 4 != 0 {
            return Err(DecodeError::Unsupported("this kind of sound in a SMAF file"));
        }
        let rates = [4000, 8000, 11025, 22050, 44100];
        let rate = *rates
            .get(usize::from(format & 15))
            .ok_or(DecodeError::Invalid("the sample rate of a SMAF file is not possible"))?;
        let mut sounds = LAYOUT.chunks(parts).filter(|part| part.name.starts_with(b"Awa"));
        let sound = sounds.next().ok_or(DecodeError::Invalid("a SMAF file has no sound"))?;
        let speakers = Speaker::usual(1 + usize::from(format >> 7));
        let decoder = Decoder::new(Format::Yamaha, rate, &speakers)?;
        Ok(SmafFile(PcmFile::with_blocks(decoder, sound.data, None)))
    }
}
