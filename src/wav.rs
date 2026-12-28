//! WAV files, also the large ones (RF64 and BW64).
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

use crate::error::{DecodeError, Result};
use crate::frame::Speaker;
use crate::pcm::{Decoder, Encoding, Format};

/// A WAV file in memory.
#[derive(Clone, Debug)]
pub struct WavFile<'a> {
    format: Format,
    sample_rate: u32,
    speakers: Vec<Speaker>,
    data: &'a [u8],
}

const NO_FORMAT: DecodeError = DecodeError::Invalid("a WAV file does not say what it holds");

/// The rest of the identifier that starts with a format code, in WAV files with more than two
/// channels or 16 bits.
const SUBFORMAT: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];

impl<'a> WavFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let big_endian = match (file.get(..4), file.get(8..12)) {
            (Some(b"RIFF" | b"RF64" | b"BW64"), Some(b"WAVE")) => false,
            (Some(b"RIFX"), Some(b"WAVE")) => true,
            _ => return Err(DecodeError::Invalid("this is not a WAV file")),
        };
        let number = |bytes: &[u8]| {
            let add = |sum, &byte: &u8| sum << 8 | u64::from(byte);
            if big_endian {
                bytes.iter().fold(0, add)
            } else {
                bytes.iter().rev().fold(0, add)
            }
        };
        let mut rest = &file[12..];
        let mut wav = None;
        let mut large_size = None;
        while let Some((head, after)) = rest.split_at_checked(8) {
            let mut size = number(&head[4..]);
            if &head[..4] == b"data" {
                let mut wav: WavFile = wav.ok_or(NO_FORMAT)?;
                // Programs that write to a pipe do not know the size.
                if size == 0xffff_ffff || size == 0 {
                    size = large_size.unwrap_or(u64::MAX);
                }
                let size = usize::try_from(size).unwrap_or(usize::MAX).min(after.len());
                wav.data = &after[..size];
                return Ok(wav);
            }
            let size = usize::try_from(size).unwrap_or(usize::MAX);
            let content = after.get(..size).ok_or(NO_FORMAT)?;
            match &head[..4] {
                b"fmt " => wav = Some(Self::read_format(content, number, big_endian)?),
                b"ds64" => {
                    large_size = content.get(8..16).map(number).filter(|&size| size != 0);
                }
                _ => {}
            }
            // Parts start at an even position.
            rest = after.get(size + size % 2..).unwrap_or(&[]);
        }
        Err(DecodeError::Invalid("a WAV file has no sound"))
    }

    fn read_format(
        content: &[u8],
        number: impl Fn(&[u8]) -> u64,
        big_endian: bool,
    ) -> Result<Self> {
        let field = |start: usize, size: usize| content.get(start..start + size).map(&number);
        let field = |start, size| field(start, size).ok_or(NO_FORMAT);
        let mut code = field(0, 2)?;
        let channels = field(2, 2)? as usize;
        let sample_rate = field(4, 4)? as u32;
        let block = field(12, 2)? as usize;
        let mut speakers = Speaker::usual(channels);
        if code == 0xfffe {
            speakers = named_speakers(field(20, 4)?, channels);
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
        let format = Format { encoding, bytes, big_endian };
        Ok(WavFile { format, sample_rate, speakers, data: &[] })
    }

    /// How the samples are stored.
    pub fn format(&self) -> Format {
        self.format
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the channels are stored.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The stored samples.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The number of samples in each channel.
    pub fn len(&self) -> usize {
        self.data.len() / (self.format.bytes * self.speakers.len())
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Makes a decoder for the [`data`](Self::data).
    pub fn decoder(&self) -> Result<Decoder> {
        Decoder::new(self.format, self.sample_rate, &self.speakers)
    }
}

/// The speakers for the bits of a mask.
fn named_speakers(mask: u64, channels: usize) -> Vec<Speaker> {
    use Speaker::*;
    const SPEAKERS: [Speaker; 18] = [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        BackLeft,
        BackRight,
        FrontLeftOfCenter,
        FrontRightOfCenter,
        BackCenter,
        SideLeft,
        SideRight,
        TopCenter,
        TopFrontLeft,
        TopFrontCenter,
        TopFrontRight,
        TopBackLeft,
        TopBackCenter,
        TopBackRight,
    ];
    if mask == 0 {
        return Speaker::usual(channels);
    }
    let named = SPEAKERS.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1);
    let mut speakers: Vec<_> = named.map(|(_, &speaker)| speaker).take(channels).collect();
    speakers.resize(channels, Unknown);
    speakers
}
