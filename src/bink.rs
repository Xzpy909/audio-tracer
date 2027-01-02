//! Bink, the sound of most videos in games (`.bik` and `.bk2`).
//!
//! ```no_run
//! let file = std::fs::read("moonforge.bik")?;
//! for number in 0..audio_tracer::bink::tracks(&file)? {
//!     let track = audio_tracer::bink::BinkFile::with_track(&file, number)?;
//!     for frame in track.frames() {
//!         let frame = frame?;
//!         println!("{} samples for {:?}", frame.len(), frame.speakers());
//!     }
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::Order;
use crate::dct::{Dct3, Waves};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::low_bits::BitReader;
use std::iter;

const NOT_BINK: DecodeError = DecodeError::Invalid("this is not Bink");
const CUT_OFF: DecodeError = DecodeError::Invalid("a Bink packet is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("a Bink packet is damaged");

/// The start of a video.
#[derive(Clone, Copy, Debug)]
struct Header<'a> {
    file: &'a [u8],
    frames: usize,
    tracks: usize,
    /// Where the lists of the tracks start.
    start: usize,
}

impl<'a> Header<'a> {
    fn read(file: &'a [u8]) -> Result<Self> {
        let header = Header { file, frames: 0, tracks: 0, start: 0 };
        let start = match file {
            [b'B', b'I', b'K', b'b' | b'f'..=b'i', ..] => 44,
            [b'K', b'B', b'2', b'a' | b'd' | b'f'..=b'h', ..] => 44,
            [b'B', b'I', b'K', b'k', ..] | [b'K', b'B', b'2', b'i'..=b'k', ..] => 48,
            _ => return Err(NOT_BINK),
        };
        let (frames, tracks) = (header.field(8)?, header.field(40)?);
        if tracks > 256 {
            return Err(NOT_BINK);
        }
        Ok(Header { file, frames, tracks, start })
    }

    fn field(&self, start: usize) -> Result<usize> {
        let field = Order::Little.field(self.file, start, 4);
        Ok(field.ok_or(DecodeError::Invalid("the start of a Bink file is cut off"))? as usize)
    }

    /// The bytes of a frame of the video. The sound of all tracks comes first.
    fn frame(&self, number: usize) -> Result<&'a [u8]> {
        let places = self.start + 12 * self.tracks + 4 * number;
        // The lowest bit is for the video.
        let (start, end) = (self.field(places)? & !1, self.field(places + 4)? & !1);
        self.file.get(start..end).ok_or(CUT_OFF)
    }

    /// The packet of a track in a frame. It is empty if there is no new sound.
    fn packet(&self, number: usize, track: usize) -> Result<&'a [u8]> {
        let mut frame = self.frame(number)?;
        for i in 0..=track {
            let (size, rest) = frame.split_first_chunk().ok_or(CUT_OFF)?;
            let size = u32::from_le_bytes(*size) as usize;
            let (packet, rest) = rest.split_at_checked(size).ok_or(CUT_OFF)?;
            if i == track {
                return Ok(packet);
            }
            frame = rest;
        }
        Ok(&[])
    }
}

/// How many tracks of sound a video has. Each one can have another language, or other speakers.
pub fn tracks(file: &[u8]) -> Result<usize> {
    Ok(Header::read(file)?.tracks)
}

/// A track of a video in memory.
#[derive(Clone, Debug)]
pub struct BinkFile<'a> {
    header: Header<'a>,
    track: usize,
    decoder: Decoder,
}

impl<'a> BinkFile<'a> {
    /// Takes the first track of a video.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        BinkFile::with_track(file, 0)
    }

    /// Takes any track of a video. The first one is number 0.
    pub fn with_track(file: &'a [u8], track: usize) -> Result<Self> {
        let header = Header::read(file)?;
        if track >= header.tracks {
            return Err(DecodeError::Unsupported("a video without this track of sound"));
        }
        let settings = header.field(header.start + 4 * (header.tracks + track))?;
        let kind = if settings >> 28 & 1 == 1 { Kind::Dct } else { Kind::Rdft };
        let speakers = Speaker::usual(1 + (settings >> 29 & 1));
        let is_old = file.starts_with(b"BIKb");
        let decoder = Decoder::with_version(settings as u32 & 0xffff, &speakers, kind, is_old)?;
        Ok(BinkFile { header, track, decoder })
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
        let mut is_over = false;
        let packets = (0..header.frames).map_while(move |number| {
            let packet = header.packet(number, track);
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

/// The two kinds of Bink audio. They are different in how lines turn into samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Each channel has a DCT of its own.
    Dct,
    /// The samples of two channels are mixed like one, and turned by an RDFT.
    Rdft,
}

#[derive(Clone, Debug)]
enum Transform {
    Dct(Dct3),
    Rdft(Waves),
}

/// Up to which frequency each band goes, in Hz.
const BANDS: [u32; 24] = [
    100, 200, 300, 400, 510, 630, 770, 920, 1080, 1270, 1480, 1720, 2000, 2320, 2700, 3150, 3700,
    4400, 5300, 6400, 7700, 9500, 12000, 15500,
];
/// How many groups of eight lines have the same size.
const RUNS: [usize; 16] = [2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 32, 64];

/// Decodes packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    sample_rate: u32,
    speakers: Vec<Speaker>,
    /// Whether this is version b, which is older than all others.
    is_old: bool,
    transform: Transform,
    /// Where each band ends. The first one starts at line 2.
    bands: Vec<usize>,
    lines: Vec<f32>,
    /// The end of the last block of each channel, which fades into the next one.
    last: Option<Vec<Vec<f32>>>,
}

impl Decoder {
    /// Makes a decoder for one or two speakers.
    ///
    /// For the packets of the oldest version, `BIKb`, [`BinkFile::decoder`] makes one.
    pub fn new(sample_rate: u32, speakers: &[Speaker], kind: Kind) -> Result<Self> {
        Decoder::with_version(sample_rate, speakers, kind, false)
    }

    fn with_version(
        sample_rate: u32,
        speakers: &[Speaker],
        kind: Kind,
        is_old: bool,
    ) -> Result<Self> {
        if sample_rate == 0 || !(1..=2).contains(&speakers.len()) {
            return Err(DecodeError::Unsupported("this format of Bink sound"));
        }
        let samples = match sample_rate {
            ..22050 => 512,
            22050..44100 => 1024,
            44100.. => 2048,
        };
        let (size, rate) = match kind {
            Kind::Dct => (samples, sample_rate),
            Kind::Rdft => {
                let together = if is_old { 1 } else { speakers.len() };
                (samples * together, sample_rate * speakers.len() as u32)
            }
        };
        let highest = rate.div_ceil(2);
        let ends = BANDS.iter().take_while(|&&end| end < highest);
        let end = |&end| 2 * (end as usize * (size / 2) / highest as usize).max(1);
        Ok(Decoder {
            sample_rate,
            speakers: speakers.to_vec(),
            is_old,
            transform: match kind {
                Kind::Dct => Transform::Dct(Dct3::new(size)),
                Kind::Rdft => Transform::Rdft(Waves::new(size)),
            },
            bands: ends.map(end).chain([size]).collect(),
            lines: vec![0.0; size],
            last: None,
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

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Decodes a packet. It starts with four bytes that say how much sound there is.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let (size, packet) = packet.split_first_chunk().ok_or(CUT_OFF)?;
        let count = self.speakers.len();
        // The size is the one in 16 bits.
        let length = u32::from_le_bytes(*size) as usize / (2 * count);
        let mut channels = vec![Vec::new(); count];
        let mut bits = BitReader::new(packet);
        while channels[0].len() < length && bits.remaining() > 0 {
            self.decode_block(&mut bits, &mut channels)?;
            // Each block starts at a multiple of four bytes.
            let rest = bits.remaining() % 32;
            let gap = (rest + 32 - packet.len() % 4 * 8) % 32;
            bits.skip(gap.min(bits.remaining()))?;
        }
        let mut frame = Frame::new(self.sample_rate, &self.speakers, channels);
        frame.trim(0, length);
        Ok(frame)
    }

    fn decode_block(&mut self, bits: &mut BitReader, channels: &mut [Vec<f32>]) -> Result<()> {
        let size = self.lines.len();
        let scale = 2.0 / (size as f32).sqrt() / 32768.0;
        let mut blocks: Vec<Vec<f32>> = Vec::with_capacity(channels.len());
        match &mut self.transform {
            Transform::Dct(transform) => {
                bits.skip(2)?;
                for _ in 0..channels.len() {
                    read_lines(&self.bands, self.is_old, bits, &mut self.lines)?;
                    transform.run(&mut self.lines);
                    blocks.push(self.lines.iter().map(|sample| sample * scale).collect());
                }
            }
            Transform::Rdft(transform) => {
                read_lines(&self.bands, self.is_old, bits, &mut self.lines)?;
                transform.run(&mut self.lines);
                for channel in 0..channels.len() {
                    let samples = self.lines.iter().skip(channel).step_by(channels.len());
                    blocks.push(samples.map(|sample| sample * scale).collect());
                }
            }
        }

        let length = blocks[0].len();
        let overlap = length / 16;
        if let Some(last) = &self.last {
            // The fade goes on from one channel to the other.
            let count = channels.len();
            for (channel, (block, last)) in blocks.iter_mut().zip(last).enumerate() {
                for (i, (sample, last)) in block.iter_mut().zip(last).enumerate() {
                    let part = (i * count + channel) as f32 / (overlap * count) as f32;
                    *sample = last * (1.0 - part) + *sample * part;
                }
            }
        }
        for (channel, block) in channels.iter_mut().zip(&blocks) {
            channel.extend_from_slice(&block[..length - overlap]);
        }
        self.last = Some(blocks.iter().map(|block| block[length - overlap..].to_vec()).collect());
        Ok(())
    }
}

/// Reads the lines of a block.
fn read_lines(
    bands: &[usize],
    is_old: bool,
    bits: &mut BitReader,
    lines: &mut [f32],
) -> Result<()> {
    let size = lines.len();
    for line in &mut lines[..2] {
        if is_old {
            *line = f32::from_bits(bits.bits(32)?);
            continue;
        }
        let exponent = bits.bits(5)? as i32;
        let value = bits.bits(23)? as f32 * ((exponent - 23) as f32).exp2();
        *line = if bits.flag()? { -value } else { value };
    }
    let mut steps = [0.0; BANDS.len() + 1];
    for step in &mut steps[..bands.len()] {
        // Each one is louder by 1.33 dB.
        *step = 10f32.powf(0.0664 * bits.bits(8)?.min(95) as f32);
    }
    // The bands that are not read yet, and the step of the one before
    let mut next = iter::once(2).chain(bands.iter().copied()).zip(steps).peekable();
    let mut step = 0.0;
    let mut start = 2;
    while start < size {
        let count = match is_old {
            true => 2,
            false if bits.flag()? => RUNS[bits.size(4)?],
            false => 1,
        };
        let end = (start + 8 * count).min(size);
        let width = bits.bits(4)?;
        if width == 0 {
            lines[start..end].fill(0.0);
            while let Some(band) = next.next_if(|&(start, _)| start < end) {
                step = band.1;
            }
        } else {
            for (i, line) in (start..end).zip(&mut lines[start..end]) {
                // Some formats have an empty band at the start. Then the step stays until the next
                // lines without sound.
                if let Some(band) = next.next_if(|&(start, _)| start == i) {
                    step = band.1;
                }
                let value = bits.bits(width)? as f32 * step;
                *line = if value > 0.0 && bits.flag()? { -value } else { value };
            }
        }
        start = end;
    }
    if lines.iter().any(|line| !line.is_finite()) {
        return Err(DAMAGED);
    }
    Ok(())
}
