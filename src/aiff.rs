//! AIFF files, also with the newer kind of samples (AIFF-C).
//!
//! ```no_run
//! let file = std::fs::read("moonforge.aiff")?;
//! let aiff = audio_tracer::aiff::AiffFile::new(&file)?;
//! for frame in aiff.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::labels;
use crate::pcm::{Encoding, Format, PcmFile};
use crate::{adpcm, g722, gsm, mace};
use std::ops::Deref;

/// An AIFF file in memory. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct AiffFile<'a>(PcmFile<'a>);

impl<'a> Deref for AiffFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

const NO_FORMAT: DecodeError = DecodeError::Invalid("an AIFF file does not say what it holds");
const LAYOUT: Layout = Layout { order: Order::Big, name: 4, size: 4, counted: 0, align: 2 };

impl<'a> AiffFile<'a> {
    /// Reads a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let is_new = match (file.get(..4), file.get(8..12)) {
            (Some(b"FORM"), Some(b"AIFF")) => false,
            (Some(b"FORM"), Some(b"AIFC")) => true,
            _ => return Err(DecodeError::Invalid("this is not an AIFF file")),
        };
        // The parts can come in any order.
        let (mut format, mut speakers, mut sound) = (None, None, None);
        for chunk in LAYOUT.chunks(&file[12..]) {
            match chunk.name {
                b"COMM" if format.is_none() => format = Some(Common::read(chunk.data, is_new)?),
                b"CHAN" => speakers = labels::read(chunk.data),
                b"SSND" if sound.is_none() => {
                    let skip = Order::Big.field(chunk.data, 0, 4).unwrap_or(0) as usize;
                    sound = chunk.data.get(8..).and_then(|data| data.get(skip..));
                }
                _ => {}
            }
        }
        let common = format.ok_or(NO_FORMAT)?;
        let data = match sound {
            Some(data) => data,
            // Files without sound do not need this part.
            None if common.length == 0 => &[],
            None => return Err(DecodeError::Invalid("an AIFF file has no sound")),
        };
        let speakers = speakers
            .filter(|speakers| speakers.len() == common.channels)
            .unwrap_or_else(|| Speaker::usual(common.channels));
        // Programs that write to a pipe do not know the length.
        let cut = |block: usize| {
            let size = common.length.saturating_mul(block);
            if common.length == 0 {
                data
            } else {
                &data[..size.min(data.len())]
            }
        };
        let sample_rate = common.sample_rate;
        // The length of these is the number of packets, or of bytes.
        let one_channel = || match common.channels {
            1 => Ok(()),
            _ => Err(DecodeError::Unsupported("this kind of sound with more than one channel")),
        };
        match common.format {
            Stored::Pcm(format) => {
                let data = cut(format.bytes * common.channels);
                PcmFile::new(format, sample_rate, &speakers, data).map(AiffFile)
            }
            Stored::Ima => {
                let decoder = adpcm::Decoder::new(adpcm::Format::Apple, sample_rate, &speakers)?;
                let data = cut(decoder.block());
                Ok(AiffFile(PcmFile::with_blocks(decoder, data, None)))
            }
            Stored::Power(format) => {
                let decoder = adpcm::Decoder::new(format, sample_rate, &speakers)?;
                Ok(AiffFile(PcmFile::with_blocks(decoder, data, None)))
            }
            Stored::Mace(kind) => {
                let decoder = mace::Decoder::new(kind, sample_rate, &speakers)?;
                let data = cut(decoder.block());
                Ok(AiffFile(PcmFile::with_blocks(decoder, data, None)))
            }
            Stored::Gsm => {
                one_channel()?;
                let decoder = gsm::Decoder::new(gsm::Packing::Usual, sample_rate);
                Ok(AiffFile(PcmFile::with_blocks(decoder, data, None)))
            }
            Stored::G722 => {
                one_channel()?;
                Ok(AiffFile(PcmFile::with_blocks(g722::Decoder::new(sample_rate), data, None)))
            }
            Stored::G726 => {
                // Only the sizes tell how many bits a sample has.
                let bits = (data.len() * 8 / common.length.max(1)).clamp(2, 5) as u32;
                let format = adpcm::Format::g726(bits, false);
                let decoder = adpcm::Decoder::new(format, sample_rate, &speakers)?;
                let length = Some(common.length as u64);
                Ok(AiffFile(PcmFile::with_blocks(decoder, data, length)))
            }
        }
    }
}

/// How the sound is stored.
enum Stored {
    Pcm(Format),
    Ima,
    /// The two kinds of the 3DO.
    Power(adpcm::Format),
    Mace(mace::Kind),
    Gsm,
    G722,
    G726,
}

/// What the part with the settings says.
struct Common {
    format: Stored,
    sample_rate: u32,
    channels: usize,
    /// The samples of each channel, or the packets if they are compressed.
    length: usize,
}

impl Common {
    fn read(content: &[u8], is_new: bool) -> Result<Self> {
        let field = |start, size| Order::Big.field(content, start, size).ok_or(NO_FORMAT);
        let channels = field(0, 2)? as usize;
        let length = field(2, 4)? as usize;
        let depth = field(6, 2)? as usize;
        // A floating point number with 80 bits
        let (exponent, mantissa) = (field(8, 2)?, field(10, 8)?);
        let sample_rate = (mantissa as f64 * 2f64.powi(exponent as i32 - 16383 - 63)).round();
        if channels == 0 || !(1.0..=f64::from(u32::MAX)).contains(&sample_rate) {
            return Err(DecodeError::Invalid("the format of an AIFF file is not possible"));
        }
        let sample_rate = sample_rate as u32;
        let whole = |big_endian| {
            let format =
                Format { encoding: Encoding::Signed, bytes: depth.div_ceil(8), big_endian };
            if (1..=32).contains(&depth) {
                Ok(format)
            } else {
                Err(DecodeError::Unsupported("AIFF samples of this size"))
            }
        };
        let common = |format| Ok(Common { format, sample_rate, channels, length });
        let other = |encoding, bytes| Ok(Format { encoding, bytes, big_endian: true });
        let kind = if is_new { content.get(18..22).ok_or(NO_FORMAT)? } else { b"NONE" };
        let format = match kind {
            b"NONE" | b"twos" => whole(true),
            b"sowt" => whole(false),
            b"raw " => Ok(Format { encoding: Encoding::Unsigned, ..whole(true)? }),
            b"in24" => other(Encoding::Signed, 3),
            b"in32" => other(Encoding::Signed, 4),
            b"42ni" => Ok(Format { encoding: Encoding::Signed, bytes: 3, big_endian: false }),
            b"23ni" => Ok(Format { encoding: Encoding::Signed, bytes: 4, big_endian: false }),
            b"fl32" | b"FL32" => other(Encoding::Float, 4),
            b"fl64" | b"FL64" => other(Encoding::Float, 8),
            b"ulaw" | b"ULAW" => other(Encoding::MuLaw, 1),
            b"alaw" | b"ALAW" => other(Encoding::ALaw, 1),
            b"ima4" => return common(Stored::Ima),
            b"SDX2" => return common(Stored::Power(adpcm::Format::Sdx2)),
            b"CBD2" => return common(Stored::Power(adpcm::Format::Cbd2)),
            b"MAC3" => return common(Stored::Mace(mace::Kind::Three)),
            b"MAC6" => return common(Stored::Mace(mace::Kind::Six)),
            b"GSM " | b"agsm" => return common(Stored::Gsm),
            b"G722" => return common(Stored::G722),
            b"G726" => return common(Stored::G726),
            _ => Err(DecodeError::Unsupported("this kind of sound in an AIFF file")),
        }?;
        common(Stored::Pcm(format))
    }
}
