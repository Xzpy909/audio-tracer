//! Uncompressed sound, and the µ-law and A-law of telephones.
//!
//! ```
//! use audio_tracer::pcm::{Decoder, Encoding, Format};
//! use audio_tracer::Speaker;
//!
//! let format = Format::new(Encoding::Signed, 2, false);
//! let speakers = [Speaker::FrontLeft, Speaker::FrontRight];
//! let mut decoder = Decoder::new(format, 48000, &speakers)?;
//! let frame = decoder.decode(&[0x00, 0x40, 0x00, 0x80])?;
//! assert_eq!(frame.channels(), [[0.5], [-1.0]]);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::{adpcm, adx, atrac9, dfpwm, g722, g7231, g728, g729, gsm, ilbc, mace};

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
}

/// How samples are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Format {
    /// What the bits mean.
    pub encoding: Encoding,
    /// The size of a sample: 1 to 8 for whole numbers, 4 or 8 for [`Encoding::Float`], and 1 for
    /// µ-law and A-law. If a sample has fewer bits than its bytes, they are at the top.
    pub bytes: usize,
    /// Whether the most significant byte comes first.
    pub big_endian: bool,
}

impl Format {
    /// Describes samples of this many bytes.
    pub fn new(encoding: Encoding, bytes: usize, big_endian: bool) -> Self {
        Format { encoding, bytes, big_endian }
    }
}

/// Turns stored samples into sound.
#[derive(Clone, Debug)]
pub struct Decoder {
    format: Format,
    sample_rate: u32,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
}

impl Decoder {
    /// Makes a decoder for channels that are stored in the order of `speakers`.
    pub fn new(format: Format, sample_rate: u32, speakers: &[Speaker]) -> Result<Self> {
        let good = match format.encoding {
            Encoding::Signed | Encoding::Unsigned => (1..=8).contains(&format.bytes),
            Encoding::Float => matches!(format.bytes, 4 | 8),
            Encoding::MuLaw | Encoding::ALaw => format.bytes == 1,
        };
        if !good {
            return Err(DecodeError::Unsupported("samples of this size"));
        }
        if speakers.is_empty() {
            return Err(DecodeError::Invalid("there are no channels"));
        }
        Ok(Decoder {
            format,
            sample_rate,
            stored: speakers.to_vec(),
            speakers: Speaker::sorted(speakers),
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The size of one sample of all channels.
    pub fn block(&self) -> usize {
        self.format.bytes * self.speakers.len()
    }

    /// Decodes any number of samples. If the last one is cut off, it is left out.
    pub fn decode(&mut self, data: &[u8]) -> Result<Frame> {
        let size = self.format.bytes;
        let channel = |i: usize| -> Vec<f32> {
            let blocks = data.chunks_exact(self.block());
            blocks.map(|block| self.sample(&block[i * size..][..size])).collect()
        };
        let channels = (0..self.stored.len()).map(channel).collect();
        Ok(Frame::new(self.sample_rate, &self.stored, channels))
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
        }
    }
}

/// The sound of a file in memory: uncompressed, as ADPCM, or in another format that is made of packets
/// with the same size. The modules for the kinds of files make it.
#[derive(Clone, Debug)]
pub struct PcmFile<'a> {
    decoder: AnyDecoder,
    /// The samples at the start that are left out.
    skip: usize,
    /// The samples in each channel, without those.
    length: u64,
    data: &'a [u8],
}

/// The uncompressed samples in a frame.
const FRAME: usize = 4096;

impl<'a> PcmFile<'a> {
    /// Makes a file with uncompressed samples.
    pub(crate) fn new(
        format: Format,
        sample_rate: u32,
        speakers: &[Speaker],
        data: &'a [u8],
    ) -> Result<Self> {
        let decoder = Decoder::new(format, sample_rate, speakers)?;
        let length = (data.len() / decoder.block()) as u64;
        Ok(PcmFile { decoder: decoder.into(), skip: 0, length, data })
    }

    /// Makes a file with packets. The length is what the file says about its samples.
    pub(crate) fn with_blocks(
        decoder: impl Into<AnyDecoder>,
        data: &'a [u8],
        length: Option<u64>,
    ) -> Self {
        let decoder = decoder.into();
        let (block, samples) = decoder.sizes();
        let whole = (data.len() / block) as u64 * samples as u64;
        let total = whole + decoder.samples_in(data.len() % block) as u64;
        // Only the last packet can have too many samples. Other lengths are wrong.
        let length = length
            .filter(|&length| length <= total && total - length < samples as u64)
            .unwrap_or(total);
        PcmFile { decoder, skip: 0, length, data }
    }

    /// Leaves out the samples before the start, and those after this length.
    pub(crate) fn cut(mut self, start: u64, length: u64) -> Self {
        let start = start.min(self.length);
        self.skip = start as usize;
        self.length = length.min(self.length - start);
        self
    }

    /// How the samples are stored, if they are uncompressed.
    pub fn format(&self) -> Option<Format> {
        match &self.decoder {
            AnyDecoder::Pcm(decoder) => Some(decoder.format),
            _ => None,
        }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.as_blocks().sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.as_blocks().speakers()
    }

    /// The speakers in the order in which the [`data`](Self::data) has their channels.
    pub fn stored_speakers(&self) -> &[Speaker] {
        self.decoder.as_blocks().stored_speakers()
    }

    /// The stored samples.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The number of samples in each channel.
    pub fn len(&self) -> u64 {
        self.length
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Decodes all samples. After a damaged packet, it goes on with the next.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let mut decoder = self.decoder.clone();
        let (block, samples) = decoder.sizes();
        let (mut skip, mut left) = (self.skip, self.length);
        self.data.chunks(block).map_while(move |packet| {
            if left == 0 {
                return None;
            }
            let start = skip.min(samples);
            skip -= start;
            let length = left.min((samples - start) as u64);
            left -= length;
            Some(decoder.as_blocks_mut().decode(packet).map(|mut frame| {
                frame.trim(start, start + length as usize);
                frame
            }))
        })
    }

    /// Makes a decoder for the [`data`](Self::data), if it is uncompressed.
    pub fn decoder(&self) -> Option<Decoder> {
        match &self.decoder {
            AnyDecoder::Pcm(decoder) => Some((**decoder).clone()),
            _ => None,
        }
    }

    /// Makes a decoder for the packets in the [`data`](Self::data), if it is ADPCM.
    ///
    /// The packets follow each other without a gap. [`block`](adpcm::Decoder::block) and
    /// [`samples`](adpcm::Decoder::samples) tell where each one is.
    pub fn adpcm_decoder(&self) -> Option<adpcm::Decoder> {
        match &self.decoder {
            AnyDecoder::Adpcm(decoder) => Some((**decoder).clone()),
            _ => None,
        }
    }
}

/// A decoder for packets that have the same size, apart from the last one.
pub(crate) trait BlockDecoder {
    fn sample_rate(&self) -> u32;
    fn speakers(&self) -> &[Speaker];
    /// In the order in which the channels are stored.
    fn stored_speakers(&self) -> &[Speaker];
    /// The bytes of a packet.
    fn block(&self) -> usize;
    /// The samples of a packet that has this many bytes.
    fn samples_in(&self, size: usize) -> usize;
    fn decode(&mut self, packet: &[u8]) -> Result<Frame>;
}

macro_rules! any_decoder {
    ($($name:ident($type:ty),)*) => {
        /// A decoder for what files can hold.
        #[derive(Clone, Debug)]
        pub(crate) enum AnyDecoder {
            $($name(Box<$type>),)*
        }

        impl AnyDecoder {
            pub(crate) fn as_blocks(&self) -> &dyn BlockDecoder {
                match self {
                    $(AnyDecoder::$name(decoder) => &**decoder,)*
                }
            }

            pub(crate) fn as_blocks_mut(&mut self) -> &mut dyn BlockDecoder {
                match self {
                    $(AnyDecoder::$name(decoder) => &mut **decoder,)*
                }
            }
        }

        $(impl From<$type> for AnyDecoder {
            fn from(decoder: $type) -> Self {
                AnyDecoder::$name(Box::new(decoder))
            }
        })*
    };
}

any_decoder! {
    Pcm(Decoder),
    Adpcm(adpcm::Decoder),
    Adx(adx::Decoder),
    Atrac9(atrac9::Decoder),
    Dfpwm(dfpwm::Decoder),
    G7231(g7231::Decoder),
    G728(g728::Decoder),
    G729(g729::Decoder),
    G722(g722::Decoder),
    Gsm(gsm::Decoder),
    Ilbc(ilbc::Decoder),
    Mace(mace::Decoder),
}

impl AnyDecoder {
    /// The bytes and the samples of a packet.
    fn sizes(&self) -> (usize, usize) {
        let decoder = self.as_blocks();
        (decoder.block(), decoder.samples_in(decoder.block()))
    }

    pub(crate) fn samples_in(&self, size: usize) -> usize {
        self.as_blocks().samples_in(size)
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    fn stored_speakers(&self) -> &[Speaker] {
        &self.stored
    }

    fn block(&self) -> usize {
        Decoder::block(self).saturating_mul(FRAME)
    }

    fn samples_in(&self, size: usize) -> usize {
        size / Decoder::block(self)
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}

/// Damaged files can have values that are not numbers.
pub(crate) fn finite(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

pub(crate) fn mu_law(code: u8) -> i16 {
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
        let format = Format::new(encoding, bytes, big_endian);
        let mut decoder = Decoder::new(format, 8000, &[Speaker::FrontCenter]).unwrap();
        decoder.decode(data).unwrap().channels()[0].clone()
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
            let format = Format::new(encoding, bytes, false);
            assert!(Decoder::new(format, 8000, &[Speaker::FrontCenter]).is_err());
        }
    }
}
