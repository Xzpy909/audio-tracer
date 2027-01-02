//! ATRAC9, a format of Sony for games.
//!
//! The files have the ending `.at9` and are WAV files, so [`WavFile`](crate::wav::WavFile) opens them.
//! Packets from other containers are decoded by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.at9")?;
//! let wav = audio_tracer::wav::WavFile::new(&file)?;
//! for frame in wav.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

// ATRAC9 is based on LibAtrac9, which has its own license, see LICENSE-ATRAC9.

mod block;
mod lines;
mod tables;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::BlockDecoder;
use block::{Block, Kind};
use lines::Synthesis;

/// The most samples of a frame.
const MOST: usize = 256;

/// Decodes ATRAC9 packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    sample_rate: u32,
    speakers: Vec<Speaker>,
    /// The bytes of a packet, and how many frames it has.
    size: usize,
    frames: usize,
    /// The samples of a frame.
    samples: usize,
    blocks: Vec<Block>,
    synthesis: Synthesis,
}

impl Decoder {
    /// Takes the four bytes with the settings. In WAV files, they come after the version, 44 bytes after the
    /// start of the `fmt ` part.
    pub fn new(settings: [u8; 4]) -> Result<Self> {
        const INVALID: DecodeError =
            DecodeError::Invalid("the settings of ATRAC9 are not possible");
        let mut bits = BitReader::new(&settings);
        if bits.bits(8)? != 0xfe {
            return Err(INVALID);
        }
        const RATES: [u32; 16] = [
            11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 44100, 48000, 64000, 88200,
            96000, 128000, 176400, 192000,
        ];
        let rate = bits.size(4)?;
        use Kind::{Low, One, Two};
        let kinds: &[Kind] = match bits.bits(3)? {
            0 => &[One],
            1 => &[One, One],
            2 => &[Two],
            3 => &[Two, One, Low, Two],
            4 => &[Two, One, Low, Two, Two],
            5 => &[Two, Two],
            _ => return Err(INVALID),
        };
        if bits.flag()? {
            return Err(INVALID);
        }
        let bytes = bits.size(11)? + 1;
        let frames = 1 << bits.bits(2)?;
        let samples = [64, 64, 128, 128, 128, 256, 256, 256][rate % 8];
        let channels = kinds.iter().map(|kind| kind.channels()).sum();
        Ok(Decoder {
            sample_rate: RATES[rate],
            speakers: Speaker::usual(channels),
            size: bytes * frames,
            frames,
            samples,
            blocks: kinds.iter().map(|&kind| Block::new(kind, rate)).collect(),
            synthesis: Synthesis::new(samples),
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

    /// The bytes of a packet.
    pub fn block(&self) -> usize {
        self.size
    }

    /// The samples of each channel in a packet.
    pub fn samples(&self) -> usize {
        self.frames * self.samples
    }

    /// Forgets the packets before. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.blocks.iter_mut().for_each(Block::reset);
    }

    /// Decodes a packet, which is a "superframe" with up to eight frames.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let result = self.decode_frames(packet);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn decode_frames(&mut self, packet: &[u8]) -> Result<Frame> {
        let packet = packet.get(..self.size);
        let packet = packet.ok_or(DecodeError::Invalid("an ATRAC9 packet is cut off"))?;
        let mut bits = BitReader::new(packet);
        let mut sound = vec![Vec::with_capacity(self.samples()); self.speakers.len()];
        for frame in 0..self.frames {
            let mut channels = sound.iter_mut();
            for block in &mut self.blocks {
                let lines = block.decode(frame == 0, &mut bits)?;
                bits.skip((8 - bits.position() % 8) % 8)?;
                for (lines, overlap) in lines.iter().zip(&mut block.overlap) {
                    if let Some(channel) = channels.next() {
                        self.synthesis.run(lines, overlap, channel);
                    }
                }
            }
        }
        Ok(Frame::new(self.sample_rate, &self.speakers, sound))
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
        self.size
    }

    fn samples_in(&self, size: usize) -> usize {
        size / self.size * self.samples()
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}
