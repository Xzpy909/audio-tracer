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
mod stream;
mod tables;

use crate::error::Result;
use crate::frame::Frame;
pub(crate) use header::Layer;
pub(crate) use stream::{LayerDecoder, LayerReader};

/// Decodes the packets of a stream, one after the other.
///
/// Streams with more than two channels give the two channels that every decoder can play.
#[derive(Clone, Debug)]
pub struct Decoder(LayerDecoder);

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder(LayerDecoder::new(Layer::Two))
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.0.reset();
    }

    /// Decodes a packet. It gives 1152 samples for each channel.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        self.0.decode(packet)
    }
}

/// Gives the packets of an `.mp2` file in memory.
///
/// Damaged parts give an error, and then it goes on with the next packet.
#[derive(Clone, Debug)]
pub struct Mp2Reader<'a>(LayerReader<'a>);

impl<'a> Mp2Reader<'a> {
    /// Reads a file from its start. A title and a name before the sound (ID3) are left out.
    pub fn new(file: &'a [u8]) -> Self {
        Mp2Reader(LayerReader::new(Layer::Two, file))
    }
}

impl<'a> Iterator for Mp2Reader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}
