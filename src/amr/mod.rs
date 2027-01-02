//! AMR, the sound of calls and voice messages on mobile phones: the kind for telephones (AMR-NB)
//! with 8 kHz, and the one with wider sound (AMR-WB) with 16 kHz.
//!
//! ```no_run
//! use audio_tracer::amr::{AmrReader, Decoder};
//!
//! let file = std::fs::read("calypso.amr")?;
//! let reader = AmrReader::new(&file)?;
//! let mut decoder = Decoder::new(reader.band());
//! for packet in reader {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples", frame.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub(crate) mod fixed;
mod narrow;
mod pause;
mod wide;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
pub(crate) use narrow::{filter, synthesize};

/// The two kinds of AMR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    /// AMR-NB, with 8 kHz.
    Narrow,
    /// AMR-WB, with 16 kHz.
    Wide,
}

/// What a packet is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Speech,
    /// Speech that was damaged on the way.
    BadSpeech,
    /// Only noise follows, but it is not described yet.
    NoiseStart,
    Noise,
    BadNoise,
    Missing,
}

const NARROW: &[u8] = b"#!AMR\n";
const WIDE: &[u8] = b"#!AMR-WB\n";
const DAMAGED: DecodeError = DecodeError::Invalid("an AMR packet is damaged");
const CUT_OFF: DecodeError = DecodeError::Invalid("an AMR packet is cut off");

impl Band {
    fn sample_rate(self) -> u32 {
        match self {
            Band::Narrow => 8000,
            Band::Wide => 16000,
        }
    }

    /// The size of a packet that starts with this byte.
    fn size(self, first: u8) -> Option<usize> {
        let sizes: [usize; 16] = match self {
            Band::Narrow => [13, 14, 16, 18, 20, 21, 27, 32, 6, 7, 6, 6, 0, 0, 0, 1],
            Band::Wide => [18, 24, 33, 37, 41, 47, 51, 59, 61, 6, 0, 0, 0, 0, 1, 1],
        };
        Some(sizes[usize::from(first >> 3 & 15)]).filter(|&size| size > 0)
    }
}

/// Reads the packets of an `.amr` or `.awb` file.
#[derive(Clone, Debug)]
pub struct AmrReader<'a> {
    band: Band,
    data: &'a [u8],
}

impl<'a> AmrReader<'a> {
    /// Takes a file with one channel.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let (band, data) = if let Some(data) = file.strip_prefix(NARROW) {
            (Band::Narrow, data)
        } else if let Some(data) = file.strip_prefix(WIDE) {
            (Band::Wide, data)
        } else if file.starts_with(b"#!AMR") {
            return Err(DecodeError::Unsupported("AMR with more than one channel"));
        } else {
            return Err(DecodeError::Invalid("this is not AMR"));
        };
        Ok(AmrReader { band, data })
    }

    /// Which AMR it is.
    pub fn band(&self) -> Band {
        self.band
    }

    /// Whether a few packets follow each other here.
    fn fits(&self, data: &[u8]) -> bool {
        let mut data = data;
        (0..4).all(|_| {
            let Some(&first) = data.first() else { return false };
            let size = self.band.size(first).filter(|_| first & 0x83 == 0);
            size.and_then(|size| data.split_at_checked(size)).is_some_and(|(_, rest)| {
                data = rest;
                true
            })
        })
    }
}

impl<'a> Iterator for AmrReader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // Some files are several ones, put together.
        let magic = if self.band == Band::Narrow { NARROW } else { WIDE };
        while let Some(rest) = self.data.strip_prefix(magic) {
            self.data = rest;
        }
        let &first = self.data.first()?;
        let Some(size) = self.band.size(first) else {
            let next = (1..self.data.len()).find(|&i| self.fits(&self.data[i..]));
            self.data = &self.data[next.unwrap_or(self.data.len())..];
            return Some(Err(DAMAGED));
        };
        let Some((packet, rest)) = self.data.split_at_checked(size) else {
            self.data = &[];
            return Some(Err(CUT_OFF));
        };
        self.data = rest;
        Some(Ok(packet))
    }
}

/// Decodes packets with 20 ms of one channel.
#[derive(Clone, Debug)]
pub struct Decoder {
    decoder: Any,
}

#[derive(Clone, Debug)]
enum Any {
    Narrow(Box<narrow::Decoder>),
    Wide(Box<wide::Decoder>),
}

impl Decoder {
    /// Makes a decoder for one kind of AMR.
    pub fn new(band: Band) -> Self {
        let decoder = match band {
            Band::Narrow => Any::Narrow(Box::new(narrow::Decoder::new())),
            Band::Wide => Any::Wide(Box::new(wide::Decoder::new())),
        };
        Decoder { decoder }
    }

    /// Which AMR it is.
    pub fn band(&self) -> Band {
        match self.decoder {
            Any::Narrow(_) => Band::Narrow,
            Any::Wide(_) => Band::Wide,
        }
    }

    /// Samples per second: 8000 or 16000.
    pub fn sample_rate(&self) -> u32 {
        self.band().sample_rate()
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Decoder::new(self.band());
    }

    /// Decodes a packet as it is in files, with its first byte that tells the bitrate. It can also be
    /// several of them, one after the other, as MP4 files have them.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let mut samples = Vec::new();
        let mut rest = packet;
        while let Some(&first) = rest.first() {
            let size = self.band().size(first).ok_or(DAMAGED)?;
            let (packet, next) = rest.split_at_checked(size).ok_or(CUT_OFF)?;
            rest = next;
            samples.extend(self.decode_one(packet)?);
        }
        if samples.is_empty() {
            return Err(CUT_OFF);
        }
        Ok(self.frame(samples))
    }

    /// Makes up the sound of a packet that got lost.
    pub fn conceal(&mut self) -> Result<Frame> {
        let samples = self.decode_one(&[15 << 3])?;
        Ok(self.frame(samples))
    }

    fn frame(&self, samples: Vec<i32>) -> Frame {
        Frame::from_whole(self.sample_rate(), self.speakers(), &[samples], 16)
    }

    fn decode_one(&mut self, packet: &[u8]) -> Result<Vec<i32>> {
        let (first, rest) = packet.split_first().ok_or(CUT_OFF)?;
        let rate = usize::from(first >> 3 & 15);
        let good = first & 4 != 0;
        let noise = match self.decoder {
            Any::Narrow(_) => 8,
            Any::Wide(_) => 9,
        };
        let kind = if rate < noise {
            if good {
                Kind::Speech
            } else {
                Kind::BadSpeech
            }
        } else if rate >= 14 {
            Kind::Missing
        } else if rate > noise {
            return Err(DecodeError::Unsupported("AMR with the noise of another format"));
        } else if !good {
            Kind::BadNoise
        } else if rest.get(4).is_some_and(|byte| byte & 0x10 != 0) {
            Kind::Noise
        } else {
            Kind::NoiseStart
        };
        let mut bits = BitReader::new(rest);
        match &mut self.decoder {
            Any::Narrow(decoder) => decoder.decode(kind, rate, &mut bits),
            Any::Wide(decoder) => decoder.decode(kind, rate, &mut bits),
        }
    }
}
