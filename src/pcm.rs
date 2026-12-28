//! Uncompressed sound, and the µ-law and A-law of telephones.
//!
//! ```
//! use audio_tracer::pcm::{Decoder, Encoding, Format};
//! use audio_tracer::Speaker;
//!
//! let format = Format { encoding: Encoding::Signed, bytes: 2, big_endian: false };
//! let speakers = [Speaker::FrontLeft, Speaker::FrontRight];
//! let decoder = Decoder::new(format, 48000, &speakers)?;
//! let frame = decoder.decode(&[0x00, 0x40, 0x00, 0x80]);
//! assert_eq!(frame.channels(), [[0.5], [-1.0]]);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

use crate::adpcm;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// What the bits of a sample mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Encoding {
    /// A whole number, with silence at 0.
    Signed,
    /// A whole number, with silence in the middle. WAV files have this for 8 bits.
    Unsigned,
    /// A floating point number from -1 to 1.
    Float,
    /// G.711 µ-law, the telephones of North America and Japan.
    MuLaw,
    /// G.711 A-law, the telephones of other countries.
    ALaw,
    /// Compressed to a few bits. [`PcmFile::frames`] and [`adpcm`] decode this, but not
    /// [`Decoder`].
    Adpcm,
}

/// How samples are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    /// What the bits mean.
    pub encoding: Encoding,
    /// The size of a sample: 1 to 8 for whole numbers, 4 or 8 for [`Encoding::Float`], 1 for µ-law
    /// and A-law, and 2 for [`Encoding::Adpcm`], which has 16 bits once it is decoded. If a sample
    /// has fewer bits than its bytes, they are at the top.
    pub bytes: usize,
    /// Whether the most significant byte comes first.
    pub big_endian: bool,
}

/// Turns stored samples into sound.
#[derive(Clone, Debug)]
pub struct Decoder {
    format: Format,
    sample_rate: u32,
    speakers: Vec<Speaker>,
}

impl Decoder {
    /// Makes a decoder for channels that are stored in the order of `speakers`.
    pub fn new(format: Format, sample_rate: u32, speakers: &[Speaker]) -> Result<Self> {
        let good = match format.encoding {
            Encoding::Signed | Encoding::Unsigned => (1..=8).contains(&format.bytes),
            Encoding::Float => matches!(format.bytes, 4 | 8),
            Encoding::MuLaw | Encoding::ALaw => format.bytes == 1,
            Encoding::Adpcm => {
                return Err(DecodeError::Unsupported("ADPCM in the decoder for uncompressed sound"))
            }
        };
        if !good {
            return Err(DecodeError::Unsupported("samples of this size"));
        }
        if speakers.is_empty() {
            return Err(DecodeError::Invalid("there are no channels"));
        }
        Ok(Decoder { format, sample_rate, speakers: speakers.to_vec() })
    }

    /// The size of one sample of all channels.
    pub fn block(&self) -> usize {
        self.format.bytes * self.speakers.len()
    }

    /// Decodes any number of samples. If the last one is cut off, it is left out.
    pub fn decode(&self, data: &[u8]) -> Frame {
        let size = self.format.bytes;
        let channel = |i: usize| -> Vec<f32> {
            let blocks = data.chunks_exact(self.block());
            blocks.map(|block| self.sample(&block[i * size..][..size])).collect()
        };
        let channels = (0..self.speakers.len()).map(channel).collect();
        Frame::new(self.sample_rate, &self.speakers, channels)
    }

    #[inline]
    fn sample(&self, stored: &[u8]) -> f32 {
        // The most significant byte goes to the top.
        let mut bytes = [0; 8];
        if self.format.big_endian {
            bytes[..stored.len()].copy_from_slice(stored);
        } else {
            for (to, &from) in bytes.iter_mut().zip(stored.iter().rev()) {
                *to = from;
            }
        }
        let bits = u64::from_be_bytes(bytes);
        const SCALE: f64 = 1.0 / (1u64 << 63) as f64;
        match self.format.encoding {
            Encoding::Signed => (bits as i64 as f64 * SCALE) as f32,
            Encoding::Unsigned => ((bits ^ 1 << 63) as i64 as f64 * SCALE) as f32,
            Encoding::Float if stored.len() == 4 => finite(f32::from_bits((bits >> 32) as u32)),
            Encoding::Float => finite(f64::from_bits(bits) as f32),
            Encoding::MuLaw => f32::from(mu_law(stored[0])) / 32768.0,
            Encoding::ALaw => f32::from(a_law(stored[0])) / 32768.0,
            Encoding::Adpcm => unreachable!("there is no such decoder"),
        }
    }
}

/// The sound of a file in memory, uncompressed or as ADPCM. The modules for the kinds of files make
/// it.
#[derive(Clone, Debug)]
pub struct PcmFile<'a> {
    pub(crate) format: Format,
    pub(crate) sample_rate: u32,
    pub(crate) speakers: Vec<Speaker>,
    pub(crate) data: &'a [u8],
    /// The decoder for [`Encoding::Adpcm`], and the samples in each channel.
    pub(crate) adpcm: Option<(adpcm::Decoder, usize)>,
}

/// The uncompressed samples in a frame.
const FRAME: usize = 4096;

impl<'a> PcmFile<'a> {
    /// Makes a file with ADPCM. The length is what the file says about its samples.
    pub(crate) fn with_adpcm(decoder: adpcm::Decoder, data: &'a [u8], length: Option<u64>) -> Self {
        let total = decoder.total_samples(data.len());
        // Only the last packet can have too many samples. Other lengths are wrong.
        let length = length
            .and_then(|length| usize::try_from(length).ok())
            .filter(|&length| length <= total && total - length < decoder.samples());
        PcmFile {
            format: Format { encoding: Encoding::Adpcm, bytes: 2, big_endian: false },
            sample_rate: decoder.sample_rate(),
            speakers: decoder.speakers().to_vec(),
            data,
            adpcm: Some((decoder, length.unwrap_or(total))),
        }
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
        match self.adpcm {
            Some((_, length)) => length,
            None => self.data.len() / (self.format.bytes * self.speakers.len()),
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Decodes all samples.
    pub fn frames(&self) -> Result<impl Iterator<Item = Result<Frame>> + use<'a>> {
        let mut decoder = match &self.adpcm {
            Some((decoder, _)) => AnyDecoder::Adpcm(decoder.clone()),
            None => AnyDecoder::Pcm(self.decoder()?),
        };
        let (block, samples) = match &decoder {
            AnyDecoder::Adpcm(decoder) => (decoder.block(), decoder.samples()),
            AnyDecoder::Pcm(decoder) => (decoder.block().saturating_mul(FRAME), FRAME),
        };
        let length = self.len();
        let packets = self.data.chunks(block).take(length.div_ceil(samples)).enumerate();
        Ok(packets.map(move |(i, packet)| {
            let mut frame = decoder.decode(packet)?;
            frame.trim(0, length - i * samples);
            Ok(frame)
        }))
    }

    /// Makes a decoder for the [`data`](Self::data), if it is uncompressed.
    pub fn decoder(&self) -> Result<Decoder> {
        Decoder::new(self.format, self.sample_rate, &self.speakers)
    }

    /// Makes a decoder for the packets in the [`data`](Self::data), if it is ADPCM.
    ///
    /// The packets follow each other without a gap. [`block`](adpcm::Decoder::block) and
    /// [`samples`](adpcm::Decoder::samples) tell where each one is.
    pub fn adpcm_decoder(&self) -> Option<adpcm::Decoder> {
        self.adpcm.as_ref().map(|(decoder, _)| decoder.clone())
    }
}

/// A decoder for what files can hold.
enum AnyDecoder {
    Pcm(Decoder),
    Adpcm(adpcm::Decoder),
}

impl AnyDecoder {
    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        match self {
            AnyDecoder::Pcm(decoder) => Ok(decoder.decode(packet)),
            AnyDecoder::Adpcm(decoder) => decoder.decode(packet),
        }
    }
}

/// Damaged files can have values that are not numbers.
fn finite(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

fn mu_law(code: u8) -> i16 {
    let code = !code;
    let size = ((i16::from(code & 15) << 3 | 0x84) << (code >> 4 & 7)) - 0x84;
    if code & 0x80 != 0 {
        -size
    } else {
        size
    }
}

fn a_law(code: u8) -> i16 {
    let code = code ^ 0x55;
    let low = i16::from(code & 15) << 4 | 8;
    let size = match code >> 4 & 7 {
        0 => low,
        exponent => (low | 0x100) << (exponent - 1),
    };
    if code & 0x80 != 0 {
        size
    } else {
        -size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(encoding: Encoding, bytes: usize, big_endian: bool, data: &[u8]) -> Vec<f32> {
        let format = Format { encoding, bytes, big_endian };
        let decoder = Decoder::new(format, 8000, &[Speaker::FrontCenter]).unwrap();
        decoder.decode(data).channels()[0].clone()
    }

    #[test]
    fn all_encodings() {
        use Encoding::*;
        assert_eq!(decode(Unsigned, 1, false, &[128, 0, 192]), [0.0, -1.0, 0.5]);
        assert_eq!(decode(Signed, 2, true, &[0x40, 0, 0x80, 0]), [0.5, -1.0]);
        assert_eq!(decode(Signed, 3, false, &[0, 0, 0x40, 9]), [0.5]);
        assert_eq!(decode(Signed, 4, false, &[0, 0, 0, 0xc0]), [-0.5]);
        assert_eq!(decode(Float, 4, false, &0.25f32.to_le_bytes()), [0.25]);
        assert_eq!(decode(Float, 8, true, &0.25f64.to_be_bytes()), [0.25]);
        assert_eq!(decode(Float, 4, false, &f32::NAN.to_le_bytes()), [0.0]);
        // The loudest and the most quiet codes of the standard
        let codes = |encoding, codes: &[u8]| -> Vec<i32> {
            decode(encoding, 1, false, codes).iter().map(|s| (s * 32768.0) as i32).collect()
        };
        assert_eq!(codes(MuLaw, &[0x00, 0x80, 0x7f, 0xff]), [-32124, 32124, 0, 0]);
        assert_eq!(codes(ALaw, &[0x2a, 0xaa, 0x55, 0xd5]), [-32256, 32256, -8, 8]);
    }

    #[test]
    fn sizes_that_do_not_exist() {
        for (encoding, bytes) in [(Encoding::Signed, 0), (Encoding::Float, 2), (Encoding::ALaw, 2)]
        {
            let format = Format { encoding, bytes, big_endian: false };
            assert!(Decoder::new(format, 8000, &[Speaker::FrontCenter]).is_err());
        }
    }
}
