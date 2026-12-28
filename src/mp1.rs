//! MP1, also known as MPEG audio layer I. It is in some old video files.
//!
//! [`Mp1Reader`] finds the packets of `.mp1` files. For other files they come from a demuxer. The
//! decoder needs no settings.
//!
//! ```no_run
//! use audio_tracer::mp1::{Decoder, Mp1Reader};
//!
//! let file = std::fs::read("moonforge.mp1")?;
//! let mut decoder = Decoder::new();
//! for packet in Mp1Reader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::error::Result;
use crate::frame::Frame;
use crate::mp2::{Layer, LayerDecoder, LayerReader};

/// Decodes the packets of a stream, one after the other.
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
        Decoder(LayerDecoder::new(Layer::One))
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.0.reset();
    }

    /// Decodes a packet. It gives 384 samples for each channel.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        self.0.decode(packet)
    }
}

/// Gives the packets of an `.mp1` file in memory.
///
/// Damaged parts give an error, and then it goes on with the next packet.
#[derive(Clone, Debug)]
pub struct Mp1Reader<'a>(LayerReader<'a>);

impl<'a> Mp1Reader<'a> {
    /// Reads a file from its start. A title and a name before the sound (ID3) are left out.
    pub fn new(file: &'a [u8]) -> Self {
        Mp1Reader(LayerReader::new(Layer::One, file))
    }
}

impl<'a> Iterator for Mp1Reader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}
