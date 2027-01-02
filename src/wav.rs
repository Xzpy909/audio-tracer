//! WAV files, also the large ones (RF64, BW64 and W64).
//!
//! ```no_run
//! let file = std::fs::read("moonforge.wav")?;
//! let wav = audio_tracer::wav::WavFile::new(&file)?;
//! for frame in wav.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::pcm::{AnyDecoder, Encoding, Format, PcmFile};
use crate::{adpcm, atrac9, dfpwm, g722, g7231, g728, g729, gsm};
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

/// The identifier of ATRAC9.
const ATRAC9: [u8; 16] = [
    0xd2, 0x42, 0xe1, 0x47, 0xba, 0x36, 0x8d, 0x4d, 0x88, 0xfc, 0x61, 0x65, 0x4f, 0x8c, 0x83, 0x6c,
];

/// The number of DFPWM there.
const DFPWM: [u8; 16] = [
    0x3a, 0xc1, 0xfa, 0x38, 0x81, 0x1d, 0x43, 0x61, 0xa4, 0x0d, 0xce, 0x53, 0xca, 0x60, 0x7c, 0xd1,
];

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
        let (mut wav, mut data) = (None, None);
        let (mut large_size, mut length) = (None, None);
        let mut delay = 0;
        for chunk in layout.chunks(file.get(start..).unwrap_or(&[])) {
            if is_w64 && chunk.name[4..] != W64_NAME {
                continue;
            }
            match &chunk.name[..4] {
                b"data" if data.is_none() => {
                    // Programs that write to a pipe do not know the size.
                    let is_unknown = chunk.size <= layout.counted || chunk.size == 0xffff_ffff;
                    if is_unknown {
                        let size = usize::try_from(large_size.unwrap_or(u64::MAX));
                        let size = size.unwrap_or(usize::MAX).min(chunk.rest.len());
                        data = Some(&chunk.rest[..size]);
                        break;
                    }
                    data = Some(chunk.data);
                }
                b"fmt " if data.is_none() => wav = Some(Sound::read(chunk.data, order)?),
                b"fact" => {
                    length = order.field(chunk.data, 0, layout.size);
                    delay = order.field(chunk.data, 8, 4).unwrap_or(0);
                }
                b"ds64" => large_size = order.field(chunk.data, 8, 8).filter(|&size| size != 0),
                _ => {}
            }
        }
        let data = data.ok_or(DecodeError::Invalid("a WAV file has no sound"))?;
        Ok(WavFile(match wav.ok_or(NO_FORMAT)? {
            Sound::Pcm { format, sample_rate, speakers } => {
                PcmFile::new(format, sample_rate, &speakers, data)?
            }
            Sound::Blocks(decoder @ AnyDecoder::Atrac9(_)) => {
                // Here the length is the one without the samples that are left out
                let file = PcmFile::with_blocks(decoder, data, None);
                file.cut(delay, length.unwrap_or(u64::MAX))
            }
            Sound::Blocks(decoder) => PcmFile::with_blocks(decoder, data, length),
        }))
    }
}

/// What the part with the settings says.
enum Sound {
    Pcm { format: Format, sample_rate: u32, speakers: Vec<Speaker> },
    Blocks(AnyDecoder),
}

impl Sound {
    fn read(content: &[u8], order: Order) -> Result<Self> {
        let field = |start, size| order.field(content, start, size).ok_or(NO_FORMAT);
        let mut code = field(0, 2)?;
        let channels = field(2, 2)? as usize;
        let sample_rate = field(4, 4)? as u32;
        let block = field(12, 2)? as usize;
        let mut speakers = Speaker::usual(channels);
        if code == 0xfffe {
            speakers = Speaker::named(field(20, 4)? as u32, channels);
            code = field(24, 2)?;
            if content.get(24..40) == Some(&ATRAC9) {
                let settings = content.get(44..48).ok_or(NO_FORMAT)?;
                let settings = [settings[0], settings[1], settings[2], settings[3]];
                return Ok(Sound::Blocks(atrac9::Decoder::new(settings)?.into()));
            }
            if content.get(24..40) == Some(&DFPWM) {
                if channels != 1 || sample_rate == 0 {
                    return Err(DecodeError::Unsupported("DFPWM with more than one channel"));
                }
                return Ok(Sound::Blocks(dfpwm::Decoder::new(sample_rate).into()));
            }
            if content.get(26..40) != Some(&SUBFORMAT) {
                return Err(DecodeError::Unsupported("this kind of sound in a WAV file"));
            }
        }
        let not_possible = DecodeError::Invalid("the format of a WAV file is not possible");
        if channels == 0 || sample_rate == 0 || block == 0 {
            return Err(not_possible);
        }
        let adpcm = match code {
            2 => Some(adpcm::Format::Microsoft { block, more_factors: more_factors(content) }),
            0x11 => Some(adpcm::Format::Ima { block, bits: field(14, 2)? as u32 }),
            0x69 => Some(adpcm::Format::Xbox),
            0x10 | 0x17 => Some(adpcm::Format::Oki),
            0x20 => Some(adpcm::Format::Yamaha),
            0x61 => Some(adpcm::Format::Dk4 { block }),
            0x62 => Some(adpcm::Format::Dk3 { block }),
            0x200 => Some(adpcm::Format::Creative),
            0x14 | 0x40 | 0x45 | 0x64 => {
                Some(adpcm::Format::g726(field(14, 2)? as u32, code != 0x40))
            }
            _ => None,
        };
        if let Some(format) = adpcm {
            if order == Order::Big {
                return Err(DecodeError::Unsupported("ADPCM with the highest byte first"));
            }
            return adpcm::Decoder::new(format, sample_rate, &speakers)
                .map(|decoder| Sound::Blocks(decoder.into()));
        }
        // The formats of telephones
        if matches!(code, 0x31 | 0x32 | 0x41 | 0x42 | 0x83 | 0x28f) && channels > 1 {
            return Err(DecodeError::Unsupported("this kind of sound with more than one channel"));
        }
        if matches!(code, 0x31 | 0x32) {
            let packing = match block {
                65 => gsm::Packing::Microsoft,
                41 if code == 0x32 => gsm::Packing::Msn,
                _ => return Err(DecodeError::Unsupported("GSM packets of this size")),
            };
            let decoder = gsm::Decoder::new(packing, sample_rate);
            return Ok(Sound::Blocks(decoder.into()));
        }
        if code == 0x41 {
            return Ok(Sound::Blocks(g728::Decoder::new().into()));
        }
        if code == 0x42 {
            let block = match block {
                _ if block.is_multiple_of(24) => 24,
                _ if block.is_multiple_of(20) => 20,
                _ => return Err(DecodeError::Unsupported("G.723.1 packets of this size")),
            };
            return Ok(Sound::Blocks(g7231::Decoder::with_block(block).into()));
        }
        if code == 0x83 {
            return Ok(Sound::Blocks(g729::Decoder::new().into()));
        }
        if code == 0x28f {
            return Ok(Sound::Blocks(g722::Decoder::new(sample_rate).into()));
        }
        if !block.is_multiple_of(channels) {
            return Err(not_possible);
        }
        let bytes = block / channels;
        let encoding = match code {
            1 if bytes == 1 => Encoding::Unsigned,
            1 => Encoding::Signed,
            3 => Encoding::Float,
            6 => Encoding::ALaw,
            7 => Encoding::MuLaw,
            0x55 => return Err(DecodeError::Unsupported("MP3 in a WAV file")),
            0x2000 => return Err(DecodeError::Unsupported("AC-3 in a WAV file")),
            0x2001 => return Err(DecodeError::Unsupported("DTS in a WAV file")),
            _ => return Err(DecodeError::Unsupported("this kind of sound in a WAV file")),
        };
        let format = Format { encoding, bytes, big_endian: order == Order::Big };
        Ok(Sound::Pcm { format, sample_rate, speakers })
    }
}

/// The factors for Microsoft ADPCM after the first seven, which are the same in all files.
fn more_factors(content: &[u8]) -> Vec<[i16; 2]> {
    let count = Order::Little.field(content, 20, 2).unwrap_or(0) as usize;
    let pairs = content.get(22..).unwrap_or(&[]).chunks_exact(4).take(count).skip(7);
    pairs.map(|p| [i16::from_le_bytes([p[0], p[1]]), i16::from_le_bytes([p[2], p[3]])]).collect()
}
