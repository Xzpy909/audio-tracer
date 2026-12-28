//! MP2, also known as MPEG audio layer II. It is in DVDs, in digital television and in radio.
//!
//! [`Mp2Reader`] finds the packets of `.mp2` files. For other files they come from a demuxer. The
//! decoder needs no settings.
//!
//! ```no_run
//! use audio_tracer::mp2::{Decoder, Mp2Reader};
//!
//! let file = std::fs::read("moonforge.mp2")?;
//! let mut decoder = Decoder::new();
//! for packet in Mp2Reader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod bands;
pub(crate) mod filter;
mod header;
mod tables;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use bands::{read_bands, BANDS, BAND_SAMPLES};
use filter::{Filter, History};
use header::{Header, HEADER_SIZE};

/// Decodes the packets of a stream, one after the other.
///
/// Streams with more than two channels give the two channels that every decoder can play.
pub struct Decoder {
    filter: Filter,
    channels: Vec<History>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

const CUT_OFF: DecodeError = DecodeError::Invalid("an MP2 frame is cut off");

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder { filter: Filter::new(), channels: Vec::new() }
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.channels.clear();
    }

    /// Decodes a packet. It gives 1152 samples for each channel.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let header = Header::read(&mut BitReader::new(packet))?;
        let mut bits = BitReader::new(packet.get(..header.size).ok_or(CUT_OFF)?);
        bits.skip(8 * HEADER_SIZE)?;
        let channels = read_bands(&header, &mut bits)?;

        self.channels.resize_with(header.channels, History::new);
        let mut output = Vec::with_capacity(header.channels);
        for (history, bands) in self.channels.iter_mut().zip(&channels) {
            let mut samples = Vec::with_capacity(BANDS * BAND_SAMPLES);
            for bands in bands {
                self.filter.join(history, bands, &mut samples);
            }
            output.push(samples);
        }
        Ok(Frame::new(header.sample_rate, &Speaker::usual(header.channels), output))
    }
}

/// Gives the packets of an `.mp2` file in memory.
///
/// Damaged parts give an error, and then it goes on with the next packet.
#[derive(Clone, Debug)]
pub struct Mp2Reader<'a> {
    file: &'a [u8],
}

impl<'a> Mp2Reader<'a> {
    /// Reads a file from its start. A title and a name before the sound (ID3) are left out.
    pub fn new(file: &'a [u8]) -> Self {
        let mut file = file;
        if let (Some(b"ID3"), Some(size)) = (file.get(..3), file.get(6..10)) {
            // Only seven bits of each byte are used.
            let size = size.iter().fold(0, |size, byte| size << 7 | usize::from(byte & 0x7f));
            file = file.get(10 + size..).unwrap_or(&[]);
        }
        Mp2Reader { file }
    }
}

impl<'a> Iterator for Mp2Reader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // Old files can have the title at the end.
        if self.file.is_empty() || (self.file.len() == 128 && self.file.starts_with(b"TAG")) {
            return None;
        }
        let error = match Header::read(&mut BitReader::new(self.file)) {
            Ok(header) if header.size <= self.file.len() => {
                let (packet, rest) = self.file.split_at(header.size);
                self.file = rest;
                return Some(Ok(packet));
            }
            Ok(_) => CUT_OFF,
            Err(error) => error,
        };
        // Go on with the next place that looks like a frame, and has another one after it. The
        // start of a frame is short, so that it can also be there by chance.
        let is_start = |i: &usize| {
            let read = |at: usize| Header::read(&mut BitReader::new(self.file.get(at..)?)).ok();
            let Some(header) = read(*i) else { return false };
            let next = i + header.size;
            next == self.file.len() || read(next).is_some_and(|next| next.is_like(&header))
        };
        let next = (1..self.file.len()).find(is_start).unwrap_or(self.file.len());
        self.file = &self.file[next..];
        Some(Err(error))
    }
}
