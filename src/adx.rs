//! ADX, the older format of CRI for games. It is a kind of ADPCM.
//!
//! [`AdxFile`] is for `.adx` files. The sound of `.sfd` videos is the same, and a demuxer gives the parts
//! of it.
//!
//! ```no_run
//! let file = std::fs::read("whiplash.adx")?;
//! let adx = audio_tracer::adx::AdxFile::new(&file)?;
//! for frame in adx.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::{BlockDecoder, PcmFile};
use std::ops::Deref;

/// An ADX file in memory. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct AdxFile<'a>(PcmFile<'a>);

impl<'a> Deref for AdxFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

const NOT_ADX: DecodeError = DecodeError::Invalid("this is not ADX");

impl<'a> AdxFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there. A part that is
    /// meant to be repeated plays once.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let decoder = Decoder::new(file)?;
        let size = decoder.length.div_ceil(SAMPLES).saturating_mul(decoder.block());
        let data = &file[decoder.start..];
        let data = &data[..size.min(data.len())];
        // A packet with this number comes after the last one. Some files count it too.
        let end = data.chunks(decoder.block()).position(|packet| packet.starts_with(&[0x80, 1]));
        let data = &data[..end.map_or(data.len(), |packets| packets * decoder.block())];
        let length = decoder.length as u64;
        Ok(AdxFile(PcmFile::with_blocks(decoder, data, Some(length))))
    }
}

/// The bytes and samples of a packet, for each channel.
const SIZE: usize = 18;
const SAMPLES: usize = 32;

/// Decodes packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// The bytes before the first packet.
    start: usize,
    sample_rate: u32,
    length: usize,
    speakers: Vec<Speaker>,
    /// The factors for the last two samples.
    factors: [i32; 2],
    /// The last two samples of each channel.
    last: Vec<[i32; 2]>,
}

impl Decoder {
    /// Makes a decoder from the start of a file or a stream, up to the letters `(c)CRI`.
    pub fn new(head: &[u8]) -> Result<Self> {
        let field = |start, size| Order::Big.field(head, start, size).ok_or(NOT_ADX);
        let start = field(2, 2)? as usize + 4;
        if field(0, 2)? != 0x8000 || start < 26 || head.get(start - 6..start) != Some(b"(c)CRI") {
            return Err(NOT_ADX);
        }
        match field(4, 1)? {
            3 => {}
            0x10 | 0x11 => {
                return Err(DecodeError::Unsupported("AHX, which is for the module ahx"))
            }
            _ => return Err(DecodeError::Unsupported("this kind of ADX")),
        }
        if (field(5, 1)?, field(6, 1)?) != (SIZE as u64, 4) {
            return Err(DecodeError::Unsupported("ADX packets of this size"));
        }
        if field(19, 1)? != 0 {
            return Err(DecodeError::Unsupported("encrypted ADX"));
        }
        let (channels, sample_rate) = (field(7, 1)? as usize, field(8, 4)? as u32);
        if channels == 0 || sample_rate == 0 {
            return Err(DecodeError::Invalid("the format of an ADX file is not possible"));
        }
        // The encoder leaves out the frequencies below a limit, and the factors depend on it.
        let angle = 2.0 * std::f64::consts::PI * field(16, 2)? as f64 / f64::from(sample_rate);
        let (a, b) = (2f64.sqrt() - angle.cos(), 2f64.sqrt() - 1.0);
        let c = (a - ((a + b) * (a - b)).max(0.0).sqrt()) / b;
        let factors = [c * 8192.0, -c * c * 4096.0].map(|factor| factor.round_ties_even() as i32);
        Ok(Decoder {
            start,
            sample_rate,
            length: field(12, 4)? as usize,
            speakers: Speaker::usual(channels),
            factors,
            last: vec![[0; 2]; channels],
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

    /// The bytes of a packet, which has 32 samples: 18 for each channel.
    pub fn block(&self) -> usize {
        SIZE * self.speakers.len()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.last.fill([0; 2]);
    }

    /// Decodes a packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        if packet.len() < self.block() {
            return Err(DecodeError::Invalid("an ADX packet is cut off"));
        }
        let [a, b] = self.factors;
        let mut channels = Vec::with_capacity(self.last.len());
        for (last, packet) in self.last.iter_mut().zip(packet.chunks_exact(SIZE)) {
            let step = i32::from(u16::from_be_bytes([packet[0], packet[1]]));
            if step & 0x8000 != 0 {
                return Err(DecodeError::Invalid("an ADX packet is damaged"));
            }
            let codes = packet[2..].iter().flat_map(|byte| [byte >> 4, byte & 15]);
            let samples = codes.map(|code| {
                let change = i32::from((code << 4) as i8 >> 4) * step;
                let sample = change + ((a * last[0] + b * last[1]) >> 12);
                *last = [sample.clamp(-0x8000, 0x7fff), last[0]];
                last[0]
            });
            channels.push(samples.collect());
        }
        Ok(Frame::from_whole(self.sample_rate, &self.speakers, &channels, 16))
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
        &self.speakers
    }

    fn block(&self) -> usize {
        Decoder::block(self)
    }

    fn samples_in(&self, size: usize) -> usize {
        size / Decoder::block(self) * SAMPLES
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}
