//! AU files from Sun and NeXT computers. They mostly end with `.au` or `.snd`.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.au")?;
//! let au = audio_tracer::au::AuFile::new(&file)?;
//! for frame in au.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::adpcm;
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::pcm::{Encoding, Format, PcmFile};
use std::ops::Deref;

/// An AU file in memory. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct AuFile<'a>(PcmFile<'a>);

impl<'a> Deref for AuFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> AuFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let order = match file.get(..4) {
            Some(b".snd") => Order::Big,
            Some(b"dns.") => Order::Little,
            _ => return Err(DecodeError::Invalid("this is not an AU file")),
        };
        let cut_off = DecodeError::Invalid("the start of an AU file is cut off");
        let field = |i: usize| order.field(file, 4 * i, 4).ok_or(cut_off);
        let (start, size) = (field(1)? as usize, field(2)?);
        let (code, sample_rate) = (field(3)?, field(4)? as u32);
        let channels = field(5)? as usize;
        let telephone = match code {
            23 => Some(adpcm::Format::g726(4, false)),
            25 => Some(adpcm::Format::g726(3, false)),
            26 => Some(adpcm::Format::g726(5, false)),
            _ => None,
        };
        let (encoding, bytes) = match code {
            _ if telephone.is_some() => (Encoding::Signed, 2),
            24 => return Err(DecodeError::Unsupported("G.722 in an AU file")),
            1 => (Encoding::MuLaw, 1),
            2..=5 => (Encoding::Signed, code as usize - 1),
            6 => (Encoding::Float, 4),
            7 => (Encoding::Float, 8),
            27 => (Encoding::ALaw, 1),
            _ => return Err(DecodeError::Unsupported("this kind of sound in an AU file")),
        };
        if !(1..=0xffff).contains(&channels) || sample_rate == 0 || start < 24 {
            return Err(DecodeError::Invalid("the format of an AU file is not possible"));
        }
        let data = file.get(start..).ok_or(cut_off)?;
        // Programs that write to a pipe do not know the size.
        let size = if size == 0xffff_ffff { data.len() } else { data.len().min(size as usize) };
        if let Some(format) = telephone {
            let decoder = adpcm::Decoder::new(format, sample_rate, &Speaker::usual(channels))?;
            return Ok(AuFile(PcmFile::with_blocks(decoder, &data[..size], None)));
        }
        let format = Format::new(encoding, bytes, order == Order::Big);
        PcmFile::new(format, sample_rate, &Speaker::usual(channels), &data[..size]).map(AuFile)
    }
}
