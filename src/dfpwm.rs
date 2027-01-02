//! DFPWM, a format with one bit for each sample, which is known from mods for the game Minecraft.
//!
//! [`DfpwmFile`] is for `.dfpwm` files. WAV files with it are read by [`wav`](crate::wav), and packets
//! from other containers by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("moonforge.dfpwm")?;
//! let dfpwm = audio_tracer::dfpwm::DfpwmFile::new(&file);
//! for frame in dfpwm.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::error::Result;
use crate::frame::{Frame, Speaker};
use crate::pcm::{BlockDecoder, PcmFile};
use std::ops::Deref;

/// A `.dfpwm` file in memory, which has one channel with 48 kHz. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct DfpwmFile<'a>(PcmFile<'a>);

impl<'a> Deref for DfpwmFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> DfpwmFile<'a> {
    /// Takes a file with the newer kind of DFPWM (1a). There is nothing in it that could be checked.
    pub fn new(file: &'a [u8]) -> Self {
        DfpwmFile(PcmFile::with_blocks(Decoder::new(48000), file, None))
    }
}

/// The bytes that are decoded at once in files.
const BLOCK: usize = 512;

/// Decodes packets with one channel. Each byte has eight samples.
#[derive(Clone, Debug)]
pub struct Decoder {
    sample_rate: u32,
    level: i32,
    /// How fast the level follows the bits.
    strength: i32,
    last_bit: bool,
    /// The last output of the filter.
    smooth: i32,
}

impl Decoder {
    /// Makes a decoder for this many samples per second, which is usually 48000.
    pub fn new(sample_rate: u32) -> Self {
        Decoder { sample_rate, level: 0, strength: 0, last_bit: false, smooth: 0 }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Decoder::new(self.sample_rate);
    }

    /// Decodes a packet of any size.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let bits = packet.iter().flat_map(|byte| (0..8).map(move |i| byte >> i & 1 == 1));
        let samples = bits.map(|bit| self.next(bit)).collect();
        Ok(Frame::from_whole(self.sample_rate, self.speakers(), &[samples], 8))
    }

    fn next(&mut self, bit: bool) -> i32 {
        let target = if bit { 127 } else { -128 };
        let before = self.level;
        self.level += (self.strength * (target - self.level) + 512) >> 10;
        if self.level == before && self.level != target {
            self.level += if bit { 1 } else { -1 };
        }
        // Bits that are the same again make it faster
        let is_same = bit == self.last_bit;
        self.strength = (self.strength + if is_same { 1 } else { -1 }).clamp(8, 1023);
        self.last_bit = bit;
        let sample = if is_same { self.level } else { (self.level + before + 1) >> 1 };
        self.smooth += (140 * (sample - self.smooth) + 128) >> 8;
        self.smooth
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn stored_speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn block(&self) -> usize {
        BLOCK
    }

    fn samples_in(&self, size: usize) -> usize {
        8 * size
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}
