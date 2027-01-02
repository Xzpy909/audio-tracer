//! Musepack, with the ending `.mpc`. This reads files of version 4 to 8.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.mpc")?;
//! let mpc = audio_tracer::musepack::MpcFile::new(&file)?;
//! for frame in mpc.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod eight;
mod frame;
mod noise;
mod old;
mod old_tables;
mod seven;
mod tables;

use crate::codes::Codes;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::tags::skip_id3;
use frame::{Bands, Synthesis, FRAME_SAMPLES};
use tables::Book;

/// How many samples the filter puts before the sound.
const DELAY: u64 = 481;

const SAMPLE_RATES: [u32; 4] = [44100, 48000, 37800, 32000];

/// What the start of a file says.
#[derive(Clone, Copy, Debug)]
struct Header {
    sample_rate: u32,
    channels: usize,
    /// The samples in each channel.
    length: u64,
    /// The samples to leave out before them.
    silence: u64,
    bands: usize,
    /// Whether bands can have the sum and the difference of the channels.
    can_be_joint: bool,
}

/// An `.mpc` file in memory.
#[derive(Clone, Debug)]
pub struct MpcFile<'a> {
    header: Header,
    speakers: Vec<Speaker>,
    content: Content<'a>,
}

#[derive(Clone, Debug)]
enum Content<'a> {
    /// Version 4 to 6. The position is the one of the first frame, in bits.
    Old {
        data: Vec<u8>,
        frames: u32,
        position: usize,
    },
    Seven {
        data: Vec<u8>,
        frames: u32,
    },
    Eight {
        data: &'a [u8],
        frames: u32,
    },
}

/// Frames that can not be read.
struct Lost {
    error: DecodeError,
    frames: u32,
}

fn codes(book: Book) -> Codes<i8> {
    let codes = book.iter().rev();
    Codes::new(codes.flat_map(|(size, values)| values.iter().rev().map(|value| (*size, *value))))
}

impl<'a> MpcFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let file = skip_id3(file);
        match file {
            [b'M', b'P', b'+', version, ..] if version & 15 == 7 => {
                let data = seven::sort_bytes(file);
                let (header, frames) = seven::read_header(&data)?;
                Ok(Self::with(header, Content::Seven { data, frames }))
            }
            [b'M', b'P', b'+', ..] => Err(DecodeError::Unsupported("this version of Musepack")),
            [b'M', b'P', b'C', b'K', rest @ ..] => {
                let (header, frames, data) = eight::read_header(rest)?;
                Ok(Self::with(header, Content::Eight { data, frames }))
            }
            _ if old::is_old(file) => {
                let data = seven::sort_bytes(file);
                let (header, frames, position) = old::read_header(file, &data)?;
                Ok(Self::with(header, Content::Old { data, frames, position }))
            }
            _ => Err(DecodeError::Invalid("this is not Musepack")),
        }
    }

    fn with(header: Header, content: Content<'a>) -> Self {
        MpcFile { header, speakers: Speaker::usual(header.channels), content }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.header.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The number of samples in each channel.
    pub fn len(&self) -> u64 {
        self.header.length
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.header.length == 0
    }

    /// Decodes the file. A frame has up to 1152 samples.
    ///
    /// What is damaged gives an error, and then it goes on after that. If the file is cut off, there
    /// is an error at its end.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let reader = match &self.content {
            Content::Old { data, frames, position } => {
                let reader = seven::Reader::old(data, self.header, *frames, *position);
                Reader::Seven(Box::new(reader))
            }
            Content::Seven { data, frames } => {
                Reader::Seven(Box::new(seven::Reader::new(data, self.header, *frames)))
            }
            Content::Eight { data, frames } => {
                Reader::Eight(Box::new(eight::Reader::new(data, self.header, *frames)))
            }
        };
        let start = DELAY + self.header.silence;
        Frames {
            reader,
            header: self.header,
            speakers: self.speakers.clone(),
            bands: Bands::new(),
            synthesis: Synthesis::new(),
            position: 0,
            start,
            end: start.saturating_add(self.header.length),
        }
    }
}

enum Reader<'a> {
    /// Older versions too
    Seven(Box<seven::Reader<'a>>),
    Eight(Box<eight::Reader<'a>>),
}

struct Frames<'a> {
    reader: Reader<'a>,
    header: Header,
    speakers: Vec<Speaker>,
    bands: Bands,
    synthesis: Synthesis,
    /// How many samples there were, with those that are left out.
    position: u64,
    start: u64,
    end: u64,
}

impl Iterator for Frames<'_> {
    type Item = Result<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.position < self.end {
            let result = match &mut self.reader {
                Reader::Seven(reader) => reader.next(&mut self.bands),
                Reader::Eight(reader) => reader.next(&mut self.bands),
            };
            match result {
                Some(Ok(())) => {}
                Some(Err(lost)) => {
                    self.position += u64::from(lost.frames) * FRAME_SAMPLES as u64;
                    return Some(Err(lost.error));
                }
                // The last samples can still be in the filter.
                None if self.end - self.position <= DELAY => self.bands = Bands::new(),
                None => {
                    self.position = self.end;
                    return Some(Err(DecodeError::Invalid("a Musepack file is cut off")));
                }
            }
            let channels = self.synthesis.run(&mut self.bands, self.header.channels);
            let mut frame = Frame::new(self.header.sample_rate, &self.speakers, channels);
            let place = |sample: u64| {
                sample.saturating_sub(self.position).min(FRAME_SAMPLES as u64) as usize
            };
            frame.trim(place(self.start), place(self.end));
            self.position += FRAME_SAMPLES as u64;
            if !frame.is_empty() {
                return Some(Ok(frame));
            }
        }
        None
    }
}
