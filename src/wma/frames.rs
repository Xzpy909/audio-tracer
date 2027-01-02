//! Finds the frames in the packets of WMA Professional and Lossless. They can go on in the next
//! packet.

use super::joined::Joined;
use super::Sound;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// Decodes one frame.
pub(crate) trait DecodeFrame {
    /// Whether frames without a size have some 0 bits and a 1 at the end.
    const HAS_END: bool;

    fn decode(&mut self, bits: &mut BitReader) -> Result<Vec<Vec<f32>>>;

    /// Forgets the frames before, because some are missing.
    fn forget(&mut self);
}

#[derive(Clone, Debug)]
pub(crate) struct Frames {
    /// The start of a frame that is not complete.
    joined: Joined,
    /// The start of a packet of XMA has other numbers.
    is_xma: bool,
    /// The number that the next packet should have.
    sequence: Option<u32>,
    /// How many bits the size of a frame has.
    size_bits: u32,
    /// Whether frames start with their size.
    has_sizes: bool,
    /// Whether another frame starts at the end of the last packet.
    has_more: bool,
}

const TOO_LONG: DecodeError = DecodeError::Invalid("a frame of WMA is longer than it says");

impl Frames {
    /// `block` is the size of a packet.
    pub fn new(block: usize, has_sizes: bool) -> Self {
        Frames {
            joined: Joined::default(),
            is_xma: false,
            sequence: None,
            size_bits: block.ilog2() + 4,
            has_sizes,
            has_more: false,
        }
    }

    /// The same for XMA.
    pub fn new_xma(block: usize) -> Self {
        Frames { is_xma: true, ..Frames::new(block, true) }
    }

    pub fn reset(&mut self) {
        self.joined.clear();
        self.has_more = false;
        self.sequence = None;
    }

    pub fn read(&mut self, packet: &[u8], decoder: &mut impl DecodeFrame, sound: &mut Sound) {
        let mut bits = BitReader::new(packet);
        if let Err(error) = self.read_packet(&mut bits, decoder, sound) {
            self.joined.clear();
            sound.push(Err(error));
        }
    }

    fn read_packet(
        &mut self,
        bits: &mut BitReader,
        decoder: &mut impl DecodeFrame,
        sound: &mut Sound,
    ) -> Result<()> {
        let sequence = bits.bits(4)?;
        bits.skip(2)?;
        let carried = bits.size(self.size_bits)?;
        if self.is_xma {
            // Instead of its number, a packet has the number of frames that start in it.
            bits.skip(11)?;
        } else {
            if self.sequence.is_some_and(|expected| expected != sequence) {
                self.joined.clear();
                decoder.forget();
            }
            self.sequence = Some((sequence + 1) % 16);
        }
        // More than there is means that the frame goes on in the next packet again.
        let goes_on = carried > bits.remaining();
        let carried = carried.min(bits.remaining());
        if carried == 0 && self.has_sizes {
            // The rest of the last packet means nothing.
            self.joined.clear();
        } else if self.joined.is_empty() {
            bits.skip(carried)?;
        } else {
            self.joined.add(bits, carried)?;
            if goes_on || (carried > 0 && bits.remaining() == 0 && !self.is_complete()) {
                return Ok(());
            }
            self.read_joined(decoder, sound);
        }
        if self.has_sizes {
            while let Some(size) = self.next_size(bits) {
                self.read_sized(bits, size, decoder, sound);
                if !self.has_more {
                    break;
                }
            }
        }
        self.joined.add(bits, bits.remaining())
    }

    /// The size of the next frame, if it is complete.
    fn next_size(&self, bits: &BitReader) -> Option<usize> {
        let size = bits.clone().size(self.size_bits).ok()?;
        (size > 0 && size <= bits.remaining()).then_some(size)
    }

    fn is_complete(&self) -> bool {
        let size = self.joined.bits().size(self.size_bits);
        !self.has_sizes || size.is_ok_and(|size| size <= self.joined.len())
    }

    /// Decodes the rest at the end of the stream.
    pub fn finish(&mut self, decoder: &mut impl DecodeFrame, sound: &mut Sound) {
        // Packets have 0 bits after the last frame. Other bits can be the start of a frame that is
        // cut off, or mean nothing, so there are no errors here.
        let has_frames = if self.has_sizes { self.has_more } else { !self.joined.is_zero() };
        if has_frames {
            let mut rest = Vec::new();
            self.read_joined(decoder, &mut rest);
            sound.extend(rest.into_iter().filter(Result::is_ok));
        }
        self.reset();
    }

    /// Decodes what goes over the start of a packet.
    fn read_joined(&mut self, decoder: &mut impl DecodeFrame, sound: &mut Sound) {
        let joined = std::mem::take(&mut self.joined);
        let mut bits = joined.bits();
        if self.has_sizes {
            if let Some(size) = self.next_size(&bits) {
                self.read_sized(&mut bits, size, decoder, sound);
            }
            return;
        }
        let mut has_more = !joined.is_empty();
        while has_more {
            let left = bits.remaining();
            match self.frame(&mut bits, left, decoder) {
                Ok((channels, more)) => {
                    sound.push(Ok(channels));
                    has_more = more;
                }
                Err(error) => {
                    sound.push(Err(error));
                    return;
                }
            }
        }
    }

    /// Decodes a frame of `size` bits, which are all there.
    fn read_sized(
        &mut self,
        bits: &mut BitReader,
        size: usize,
        decoder: &mut impl DecodeFrame,
        sound: &mut Sound,
    ) {
        let mut frame = bits.clone();
        sound.push(self.frame(&mut frame, size, decoder).map(|(channels, _)| channels));
        // The last bit tells if there is another frame.
        self.has_more = bits.skip(size - 1).and_then(|()| bits.flag()).unwrap_or(false);
    }

    /// Decodes a frame of at most `size` bits. The second result is whether another one follows.
    fn frame<D: DecodeFrame>(
        &self,
        bits: &mut BitReader,
        size: usize,
        decoder: &mut D,
    ) -> Result<(Vec<Vec<f32>>, bool)> {
        let start = bits.position();
        if self.has_sizes {
            bits.skip(self.size_bits as usize)?;
        }
        let result = decoder.decode(bits).and_then(|channels| {
            if self.has_sizes {
                // The last bit is not part of the frame.
                if bits.position() - start >= size {
                    return Err(TOO_LONG);
                }
                return Ok((channels, true));
            }
            while D::HAS_END && !bits.flag()? {}
            Ok((channels, bits.flag()?))
        });
        if result.is_err() {
            decoder.forget();
        }
        result
    }
}
