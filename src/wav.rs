//! WAV files, also the large ones (RF64, BW64 and W64).
//!
//! ```no_run
//! let file = std::fs::read("moonforge.wav")?;
//! let wav = audio_tracer::wav::WavFile::new(&file)?;
//! let decoder = wav.decoder()?;
//! for part in wav.data().chunks(4096 * decoder.block()) {
//!     let frame = decoder.decode(part);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::pcm::{Encoding, Format, PcmFile};
use std::ops::Deref;

/// A WAV file in memory. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct WavFile<'a>(PcmFile<'a>);

impl<'a> Deref for WavFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

const NO_FORMAT: DecodeError = DecodeError::Invalid("a WAV file does not say what it holds");

/// The rest of the identifier that starts with a format code, in WAV files with more than two
/// channels or 16 bits.
const SUBFORMAT: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];

/// How the names of the parts of a W64 file go on after the first four letters.
const W64_NAME: [u8; 12] = [0xf3, 0xac, 0xd3, 0x11, 0x8c, 0xd1, 0, 0xc0, 0x4f, 0x8e, 0xdb, 0x8a];
/// The same for the first part, which is around all others.
const W64_START: [u8; 12] = [0x2e, 0x91, 0xcf, 0x11, 0xa5, 0xd6, 0x28, 0xdb, 4, 0xc1, 0, 0];

impl<'a> WavFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let is_w64 = file.get(..4) == Some(b"riff") && file.get(4..16) == Some(&W64_START);
        let order = match (file.get(..4), file.get(8..12), file.get(24..28)) {
            (_, _, Some(b"wave")) if is_w64 => Order::Little,
            (Some(b"RIFF" | b"RF64" | b"BW64"), Some(b"WAVE"), _) => Order::Little,
            (Some(b"RIFX"), Some(b"WAVE"), _) => Order::Big,
            _ => return Err(DecodeError::Invalid("this is not a WAV file")),
        };
        let (layout, start) = if is_w64 {
            (Layout { order, name: 16, size: 8, counted: 24, align: 8 }, 40)
        } else {
            (Layout { order, name: 4, size: 4, counted: 0, align: 2 }, 12)
        };
        let mut wav = None;
        let mut large_size = None;
        for chunk in layout.chunks(file.get(start..).unwrap_or(&[])) {
            if is_w64 && chunk.name[4..] != W64_NAME {
                continue;
            }
            match &chunk.name[..4] {
                b"data" => {
                    let mut wav: PcmFile = wav.ok_or(NO_FORMAT)?;
                    // Programs that write to a pipe do not know the size.
                    let is_unknown = chunk.size <= layout.counted || chunk.size == 0xffff_ffff;
                    wav.data = if is_unknown {
                        let size = usize::try_from(large_size.unwrap_or(u64::MAX));
                        let size = size.unwrap_or(usize::MAX).min(chunk.rest.len());
                        &chunk.rest[..size]
                    } else {
                        chunk.data
                    };
                    return Ok(WavFile(wav));
                }
                b"fmt " => wav = Some(Self::read_format(chunk.data, order)?),
                b"ds64" => large_size = order.field(chunk.data, 8, 8).filter(|&size| size != 0),
                _ => {}
            }
        }
        Err(DecodeError::Invalid("a WAV file has no sound"))
    }

    fn read_format(content: &[u8], order: Order) -> Result<PcmFile<'a>> {
        let field = |start, size| order.field(content, start, size).ok_or(NO_FORMAT);
        let mut code = field(0, 2)?;
        let channels = field(2, 2)? as usize;
        let sample_rate = field(4, 4)? as u32;
        let block = field(12, 2)? as usize;
        let mut speakers = Speaker::usual(channels);
        if code == 0xfffe {
            speakers = Speaker::named(field(20, 4)? as u32, channels);
            code = field(24, 2)?;
            if content.get(26..40) != Some(&SUBFORMAT) {
                return Err(DecodeError::Unsupported("this kind of sound in a WAV file"));
            }
        }
        if channels == 0 || sample_rate == 0 || block == 0 || !block.is_multiple_of(channels) {
            return Err(DecodeError::Invalid("the format of a WAV file is not possible"));
        }
        let bytes = block / channels;
        let encoding = match code {
            1 if bytes == 1 => Encoding::Unsigned,
            1 => Encoding::Signed,
            3 => Encoding::Float,
            6 => Encoding::ALaw,
            7 => Encoding::MuLaw,
            2 | 0x11 => return Err(DecodeError::Unsupported("ADPCM in a WAV file")),
            0x55 => return Err(DecodeError::Unsupported("MP3 in a WAV file")),
            0x2000 => return Err(DecodeError::Unsupported("AC-3 in a WAV file")),
            0x2001 => return Err(DecodeError::Unsupported("DTS in a WAV file")),
            _ => return Err(DecodeError::Unsupported("this kind of sound in a WAV file")),
        };
        let format = Format { encoding, bytes, big_endian: order == Order::Big };
        Ok(PcmFile { format, sample_rate, speakers, data: &[] })
    }
}
