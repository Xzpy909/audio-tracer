//! Smacker, the sound of older videos in games (`.smk`).
//!
//! ```no_run
//! let file = std::fs::read("whiplash.smk")?;
//! let track = audio_tracer::smacker::SmackerFile::new(&file)?;
//! for frame in track.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::bink;
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::low_bits::BitReader;

const CUT_OFF: DecodeError = DecodeError::Invalid("a Smacker packet is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("a Smacker packet is damaged");

/// A video can have this many tracks.
const TRACKS: usize = 7;
const HEADER_SIZE: usize = 104;

/// The start of a video.
#[derive(Clone, Copy, Debug)]
struct Header<'a> {
    file: &'a [u8],
    frames: usize,
    /// Where the first frame starts.
    data: usize,
}

impl<'a> Header<'a> {
    fn read(file: &'a [u8]) -> Result<Self> {
        if !matches!(file, [b'S', b'M', b'K', b'2' | b'4', ..]) {
            return Err(DecodeError::Invalid("this is not Smacker"));
        }
        let header = Header { file, frames: 0, data: 0 };
        // A video that is played again and again has one more frame, which leads to the first one.
        let frames = header.field(12)? + (header.field(20)? & 1);
        if frames > file.len() / 5 {
            return Err(DecodeError::Invalid("the start of a Smacker file is cut off"));
        }
        let data = (HEADER_SIZE + 5 * frames).saturating_add(header.field(52)?);
        Ok(Header { file, frames, data })
    }

    fn field(&self, start: usize) -> Result<usize> {
        let field = Order::Little.field(self.file, start, 4);
        Ok(field.ok_or(DecodeError::Invalid("the start of a Smacker file is cut off"))? as usize)
    }

    /// What is known about the sound of a track, and 0 if there is none.
    fn settings(&self, track: usize) -> Result<usize> {
        self.field(72 + 4 * track)
    }

    /// The packet of a track in a frame. It is empty if there is no new sound.
    fn packet(&self, number: usize, start: usize, track: usize) -> Result<&'a [u8]> {
        let size = self.field(HEADER_SIZE + 4 * number)? & !3;
        let parts = self.file.get(HEADER_SIZE + 4 * self.frames + number).ok_or(CUT_OFF)?;
        let mut frame = self.file.get(start..).and_then(|rest| rest.get(..size)).ok_or(CUT_OFF)?;
        if parts & 1 == 1 {
            // The colors of the video
            let size = 4 * usize::from(*frame.first().ok_or(CUT_OFF)?);
            frame = frame.get(size..).ok_or(CUT_OFF)?;
        }
        for i in (0..=track).filter(|i| parts >> (i + 1) & 1 == 1) {
            let size = Order::Little.field(frame, 0, 4).ok_or(CUT_OFF)? as usize;
            let (packet, rest) = frame.split_at_checked(size).ok_or(CUT_OFF)?;
            if i == track {
                return packet.get(4..).ok_or(DAMAGED);
            }
            frame = rest;
        }
        Ok(&[])
    }
}

/// The numbers of the tracks of sound that a video has. There are up to seven.
pub fn tracks(file: &[u8]) -> Result<Vec<usize>> {
    let header = Header::read(file)?;
    let mut tracks = Vec::new();
    for track in 0..TRACKS {
        if header.settings(track)? & 0xff_ffff != 0 {
            tracks.push(track);
        }
    }
    Ok(tracks)
}

/// A track of a video in memory.
#[derive(Clone, Debug)]
pub struct SmackerFile<'a> {
    header: Header<'a>,
    track: usize,
    decoder: Decoder,
}

impl<'a> SmackerFile<'a> {
    /// Takes the first track of a video.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        SmackerFile::with_track(file, tracks(file)?.first().copied().unwrap_or(0))
    }

    /// Takes any track of a video. See [`tracks`] for the numbers.
    pub fn with_track(file: &'a [u8], track: usize) -> Result<Self> {
        let header = Header::read(file)?;
        let settings = if track < TRACKS { header.settings(track)? } else { 0 };
        let sample_rate = settings as u32 & 0xff_ffff;
        if sample_rate == 0 {
            return Err(DecodeError::Unsupported("a video without this track of sound"));
        }
        let speakers = Speaker::usual(1 + (settings >> 28 & 1));
        let depth = if settings >> 29 & 1 == 1 { 16 } else { 8 };
        let inner = if settings >> 27 & 1 == 1 {
            Inner::Bink(Box::new(bink::Decoder::new(sample_rate, &speakers, bink::Kind::Rdft)?))
        } else if settings >> 26 & 1 == 1 {
            Inner::Bink(Box::new(bink::Decoder::new(sample_rate, &speakers, bink::Kind::Dct)?))
        } else if settings >> 31 == 1 {
            Inner::Codes
        } else {
            Inner::Plain
        };
        let decoder = Decoder { sample_rate, speakers, depth, inner };
        Ok(SmackerFile { header, track, decoder })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// Decodes all packets. After a damaged one, it goes on with the next. If the file is cut off, the
    /// last frame is an error.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let (header, track) = (self.header, self.track);
        let mut decoder = self.decoder.clone();
        let (mut start, mut is_over) = (header.data, false);
        let packets = (0..header.frames).map_while(move |number| {
            let packet = header.packet(number, start, track);
            let size = header.field(HEADER_SIZE + 4 * number).unwrap_or(0) & !3;
            start = start.saturating_add(size);
            (!std::mem::replace(&mut is_over, packet.is_err())).then_some(packet)
        });
        packets.filter_map(move |packet| match packet {
            Ok([]) => None,
            Ok(packet) => Some(decoder.decode(packet)),
            Err(error) => Some(Err(error)),
        })
    }

    /// Makes a decoder for the packets.
    pub fn decoder(&self) -> Decoder {
        self.decoder.clone()
    }
}

#[derive(Clone, Debug)]
enum Inner {
    Plain,
    /// Stored as the change from one sample to the next, in codes with different lengths.
    Codes,
    Bink(Box<bink::Decoder>),
}

/// Decodes packets. [`SmackerFile::decoder`] makes one.
#[derive(Clone, Debug)]
pub struct Decoder {
    sample_rate: u32,
    speakers: Vec<Speaker>,
    depth: u32,
    inner: Inner,
}

impl Decoder {
    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        if let Inner::Bink(decoder) = &mut self.inner {
            decoder.reset();
        }
    }

    /// Decodes a packet, which is what comes after its size.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        match &mut self.inner {
            Inner::Bink(decoder) => decoder.decode(packet),
            Inner::Plain => {
                let bytes = self.depth as usize / 8;
                let samples = packet.chunks_exact(bytes).map(|sample| match *sample {
                    [low, high, ..] => i32::from(i16::from_le_bytes([low, high])),
                    _ => i32::from(sample[0]) - 128,
                });
                let samples: Vec<i32> = samples.collect();
                Ok(self.frame(&samples))
            }
            Inner::Codes => {
                let samples = self.decode_codes(packet)?;
                Ok(self.frame(&samples))
            }
        }
    }

    fn frame(&self, samples: &[i32]) -> Frame {
        let count = self.speakers.len();
        let length = samples.len() / count;
        let channel = |i| samples.iter().skip(i).step_by(count).take(length).copied().collect();
        let channels: Vec<Vec<i32>> = (0..count).map(channel).collect();
        Frame::from_whole(self.sample_rate, &self.speakers, &channels, self.depth)
    }

    /// Gives the samples of all channels after each other.
    fn decode_codes(&self, packet: &[u8]) -> Result<Vec<i32>> {
        let (size, packet) = packet.split_first_chunk().ok_or(CUT_OFF)?;
        let mut bits = BitReader::new(packet);
        if !bits.flag()? {
            return Ok(Vec::new());
        }
        let (count, bytes) = (1 + bits.size(1)?, 1 + bits.size(1)?);
        if (count, bytes) != (self.speakers.len(), self.depth as usize / 8) {
            return Err(DAMAGED);
        }
        let size = u32::from_le_bytes(*size) as usize / (bytes * count) * count;
        // Every sample needs a bit, unless there is only one code.
        if size > 8 * packet.len().max(1 << 20) {
            return Err(DAMAGED);
        }

        // One set of codes for each byte of each channel
        let mut codes = Vec::with_capacity(count * bytes);
        for _ in 0..count * bytes {
            codes.push(Codes::read(&mut bits)?);
        }
        let mut last = vec![0i16; count];
        for sample in last.iter_mut().rev() {
            *sample = match bytes {
                1 => bits.bits(8)? as i16 - 128,
                _ => (bits.bits(16)? as i16).swap_bytes(),
            };
        }
        let mut samples = Vec::with_capacity(size);
        samples.extend(last.iter().take(size).map(|&sample| i32::from(sample)));
        while samples.len() < size {
            for (last, codes) in last.iter_mut().zip(codes.chunks_exact(bytes)) {
                *last = match codes {
                    [low, high] => {
                        let bytes = [low.next(&mut bits)?, high.next(&mut bits)?];
                        last.wrapping_add(i16::from_le_bytes(bytes))
                    }
                    _ => i16::from((*last as i8).wrapping_add(codes[0].next(&mut bits)? as i8)),
                };
                samples.push(i32::from(*last));
            }
        }
        Ok(samples)
    }
}

/// A tree of codes for bytes.
#[derive(Clone, Debug)]
struct Codes {
    /// Where to go after a 0 and a 1. From 256 on, it is another entry, and below it is a byte.
    nodes: Vec<[u16; 2]>,
    root: u16,
}

impl Codes {
    fn read(bits: &mut BitReader) -> Result<Self> {
        let mut codes = Codes { nodes: Vec::new(), root: 0 };
        // Videos could also leave out a tree, but not the ones of sound.
        if !bits.flag()? {
            return Err(DAMAGED);
        }
        codes.root = codes.read_node(bits, 0)?;
        bits.skip(1)?;
        Ok(codes)
    }

    fn read_node(&mut self, bits: &mut BitReader, depth: usize) -> Result<u16> {
        if !bits.flag()? {
            return Ok(bits.bits(8)? as u16);
        }
        // There is no use for more than one code for each byte.
        if depth >= 255 || self.nodes.len() >= 255 {
            return Err(DAMAGED);
        }
        let number = self.nodes.len();
        self.nodes.push([0; 2]);
        for i in 0..2 {
            self.nodes[number][i] = self.read_node(bits, depth + 1)?;
        }
        Ok(256 + number as u16)
    }

    fn next(&self, bits: &mut BitReader) -> Result<u8> {
        let mut place = self.root;
        while place >= 256 {
            place = self.nodes[usize::from(place) - 256][bits.size(1)?];
        }
        Ok(place as u8)
    }
}
