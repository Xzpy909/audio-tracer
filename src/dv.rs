//! The sound of DV tapes and videos.
//!
//! Each frame of the video has its part of the sound between the picture. So this takes whole frames,
//! from `.dv` files or from other containers.
//!
//! ```no_run
//! use audio_tracer::dv::{Decoder, DvReader};
//!
//! let file = std::fs::read("calypso.dv")?;
//! let decoder = Decoder::new();
//! for packet in DvReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

const NOT_DV: DecodeError = DecodeError::Invalid("this is not DV");
const NO_SOUND: DecodeError = DecodeError::Invalid("a DV frame has no sound");
const DAMAGED: DecodeError = DecodeError::Invalid("the sound of a DV frame is damaged");

/// A frame has only blocks with this size.
const BLOCK_SIZE: usize = 80;
/// The first bytes of a block say what it is, and five more are for settings.
const START: usize = 8;
/// The blocks with sound in a sequence.
const BLOCKS: usize = 9;
/// How much more than the picture of a tape a frame can have: 100 megabits are four times as much.
const MOST_BLOCKS: usize = 12 * 150 * 4;

/// What the start of a block says.
enum Kind {
    /// The first block of a sequence.
    Header {
        is_first: bool,
    },
    Sound(Place),
    Other,
}

struct Place {
    /// There are 10 or 12 sequences in a frame.
    sequence: usize,
    /// Frames with 50 megabits have twice as many blocks.
    is_second_half: bool,
    block: usize,
}

impl Kind {
    fn read(block: &[u8]) -> Option<Self> {
        let &[kind, sequence, number] = block.first_chunk()?;
        let place = Place {
            sequence: usize::from(sequence >> 4),
            is_second_half: sequence & 8 != 0,
            block: number.into(),
        };
        match kind >> 5 {
            0 if number == 0 && kind & 0x1f == 0x1f => {
                Some(Kind::Header { is_first: place.sequence == 0 && !place.is_second_half })
            }
            3 if place.block < BLOCKS && sequence & 4 != 0 => Some(Kind::Sound(place)),
            _ => Some(Kind::Other),
        }
    }
}

fn is_start(file: &[u8]) -> bool {
    matches!(Kind::read(file), Some(Kind::Header { is_first: true })) && file[1] & 7 == 7
}

/// Finds the frames of a `.dv` file in memory.
#[derive(Clone, Debug)]
pub struct DvReader<'a> {
    file: &'a [u8],
}

impl<'a> DvReader<'a> {
    /// Starts at the first frame.
    pub fn new(file: &'a [u8]) -> Self {
        DvReader { file }
    }
}

impl<'a> Iterator for DvReader<'a> {
    type Item = Result<&'a [u8]>;

    /// Gives one frame. What is not one gives an error, and the next frame comes after it.
    fn next(&mut self) -> Option<Self::Item> {
        if self.file.is_empty() {
            return None;
        }
        if !is_start(self.file) {
            let start = (1..self.file.len()).find(|&at| is_start(&self.file[at..]));
            self.file = start.map_or(&[], |start| &self.file[start..]);
            return Some(Err(NOT_DV));
        }
        let mut blocks = self.file.chunks(BLOCK_SIZE).skip(1).take(MOST_BLOCKS - 1);
        let count = 1 + blocks.position(is_start).unwrap_or(MOST_BLOCKS - 1);
        let (frame, rest) = self.file.split_at((count * BLOCK_SIZE).min(self.file.len()));
        self.file = rest;
        Some(Ok(frame))
    }
}

/// Decodes the sound of DV frames.
///
/// A tape can have two sounds with two channels each, such as one that was added later. Frames with
/// 50 megabits always can.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    sound: usize,
}

/// The settings of a sound.
struct Settings {
    sample_rate: u32,
    samples: usize,
    /// With 12 bits, one half of the sequences has both channels.
    is_short: bool,
}

/// The sequences of one picture with 25 megabits, and with only the blocks of the sound.
struct Blocks<'a> {
    /// Half of the sequences. Each half has the sound of its own tracks.
    half: usize,
    blocks: Vec<Option<&'a [u8]>>,
}

impl<'a> Blocks<'a> {
    fn read(frame: &'a [u8], is_second_half: bool) -> Result<Self> {
        if !is_start(frame) {
            return Err(NOT_DV);
        }
        let half = if frame[3] & 0x80 != 0 { 6 } else { 5 };
        let mut blocks = vec![None; 2 * half * BLOCKS];
        for block in frame.chunks_exact(BLOCK_SIZE) {
            if let Some(Kind::Sound(place)) = Kind::read(block) {
                if place.is_second_half == is_second_half && place.sequence < 2 * half {
                    blocks[place.sequence * BLOCKS + place.block] = Some(block);
                }
            }
        }
        Ok(Blocks { half, blocks })
    }

    /// The blocks of one half of the sequences
    fn of_half(&self, half: usize) -> &[Option<&'a [u8]>] {
        &self.blocks[half * self.half * BLOCKS..][..self.half * BLOCKS]
    }

    fn settings(&self, half: usize) -> Result<Settings> {
        let mut blocks = self.of_half(half).iter().flatten();
        // Each block has one part of the settings, and this one starts with 0x50.
        let block = blocks.find(|block| block[3] == 0x50).ok_or(NO_SOUND)?;
        let &[more, mode, _, format] = block[4..].first_chunk().ok_or(NO_SOUND)?;
        if mode & 15 == 15 {
            return Err(NO_SOUND);
        }
        let (sample_rate, least) = match (format >> 3 & 7, self.half) {
            (0, 5) => (48000, 1580),
            (0, _) => (48000, 1896),
            (1, 5) => (44100, 1452),
            (1, _) => (44100, 1742),
            (2, 5) => (32000, 1053),
            (2, _) => (32000, 1264),
            _ => return Err(DecodeError::Unsupported("this sample rate of DV")),
        };
        let is_short = match format & 7 {
            0 => false,
            1 => true,
            _ => return Err(DecodeError::Unsupported("the sound of DV with 20 bits")),
        };
        let samples = least + usize::from(more & 63);
        let most = self.half * BLOCKS * (BLOCK_SIZE - START) / if is_short { 3 } else { 2 };
        if samples > most {
            return Err(DAMAGED);
        }
        Ok(Settings { sample_rate, samples, is_short })
    }

    /// Finds the bytes of a sample. They are far from those of the next one, so that a scratch on the
    /// tape does less harm.
    fn sample<const SIZE: usize>(&self, half: usize, index: usize) -> Option<[u8; SIZE]> {
        let round = self.half * BLOCKS;
        let sequence = (index / 3 + 2 * (index % 3)) % self.half;
        let block = 3 * (index % 3) + index % round / (round / 3);
        let block = self.of_half(half)[sequence * BLOCKS + block]?;
        block[START + SIZE * (index / round)..].first_chunk().copied()
    }
}

impl Decoder {
    /// Makes a decoder for the first sound.
    pub fn new() -> Self {
        Decoder::default()
    }

    /// Makes a decoder for the second sound, if the frames have one.
    pub fn for_second_sound() -> Self {
        Decoder { sound: 1 }
    }

    /// Decodes the sound of a frame. All settings are in it, so it does not need the one before.
    pub fn decode(&self, frame: &[u8]) -> Result<Frame> {
        let blocks = Blocks::read(frame, false)?;
        let settings = blocks.settings(0);
        if self.sound == 0 {
            return blocks.decode(&settings?, 0);
        }
        // It is either in the other half of the sequences or in the other half of the picture.
        if settings.is_ok_and(|settings| settings.is_short) {
            return blocks.decode(&blocks.settings(1)?, 1);
        }
        let blocks = Blocks::read(frame, true)?;
        blocks.decode(&blocks.settings(0)?, 0)
    }
}

impl Blocks<'_> {
    fn decode(&self, settings: &Settings, half: usize) -> Result<Frame> {
        let mut channels = vec![Vec::new(); 2];
        // A sample that was lost on the tape has the lowest number, and blocks can be missing.
        for i in 0..settings.samples {
            if settings.is_short {
                let [left, right, rest] = self.sample(half, i).unwrap_or([0x80, 0x80, 0]);
                channels[0].push(expand(u16::from_be_bytes([left, rest & 0xf0])));
                channels[1].push(expand(u16::from_be_bytes([right, rest << 4])));
            } else {
                for (half, channel) in channels.iter_mut().enumerate() {
                    let sample = self.sample(half, i).map_or(i16::MIN, i16::from_be_bytes);
                    channel.push(if sample == i16::MIN {
                        0.0
                    } else {
                        f32::from(sample) / 32768.0
                    });
                }
            }
        }
        Ok(Frame::new(settings.sample_rate, &Speaker::usual(2), channels))
    }
}

/// Makes a sample with 16 bits from the highest 12 bits of this. Loud ones have larger steps.
fn expand(sample: u16) -> f32 {
    let sample = i32::from(sample as i16 >> 4);
    if sample == -2048 {
        return 0.0;
    }
    // The largest ones count twice as much as the ones before, and so on.
    let size = if sample < 0 { -sample - 1 } else { sample };
    let shift = (size >> 8) - 1;
    let size = if shift > 0 { (size - (shift << 8)) << shift } else { size };
    (if sample < 0 { -size - 1 } else { size }) as f32 / 32768.0
}
