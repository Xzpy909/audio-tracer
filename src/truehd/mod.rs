//! Dolby TrueHD, and MLP, which it comes from. They are on Blu-ray and on DVD-Audio.
//!
//! [`TrueHdReader`] finds the packets of `.thd` and `.mlp` files. For Matroska and MP4 they come
//! from a demuxer. The decoder needs no settings.
//!
//! Nothing is lost: the samples are the same as before they were compressed.
//!
//! ```no_run
//! use audio_tracer::truehd::{Decoder, TrueHdReader};
//!
//! let file = std::fs::read("moonforge.thd")?;
//! let mut decoder = Decoder::new();
//! for packet in TrueHdReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod channels;
mod header;
mod matrix;

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use channels::{read_part, Part, Rows, CHANNELS};
use header::{is_format, Format, Header, CUT_OFF, DAMAGED, NO_START};

/// Decodes the packets of a stream, one after the other.
///
/// Streams with Dolby Atmos give the channels that every decoder can play, up to 7.1, without the
/// objects.
///
/// Only some packets have all that is needed to start. The packets before the first one of them
/// give an error, also after a damaged packet.
#[derive(Clone, Debug)]
pub struct Decoder {
    format: Option<Format>,
    parts: [Option<Part>; 4],
    rows: Box<Rows>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder { format: None, parts: [const { None }; 4], rows: Box::new([[0; CHANNELS]; 160]) }
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.format = None;
        self.parts = [const { None }; 4];
    }

    /// Decodes a packet. It gives 40 samples for each channel for 44.1 or 48 kHz, and more for
    /// higher sample rates.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let frame = self.decode_parts(packet);
        if frame.is_err() {
            // The next packets would sound wrong.
            self.reset();
        }
        frame
    }

    fn decode_parts(&mut self, packet: &[u8]) -> Result<Frame> {
        let header = Header::read(packet, self.format.as_ref().map(|format| format.parts))?;
        if packet.len() < header.size {
            return Err(CUT_OFF);
        }
        if let Some(format) = header.format {
            if self.format.as_ref() != Some(&format) {
                self.reset();
            }
            self.format = Some(format);
        }
        let format = self.format.as_ref().ok_or(NO_START)?;
        let last = format.used.ilog2() as usize;
        let mut result = (0, 0);
        for (i, part) in header.parts.iter().enumerate().take(last + 1) {
            if format.used >> i & 1 == 0 {
                continue;
            }
            let mut data = &packet[part.start..part.end];
            if part.has_check {
                let (content, check) = data.split_last_chunk::<2>().ok_or(DAMAGED)?;
                if part_check(content) != *check {
                    return Err(DAMAGED);
                }
                data = content;
            }
            let state = &mut self.parts[i];
            result = read_part(data, state, &mut self.rows, format.samples, i == last)?;
        }

        let (count, length) = result;
        let speakers = format.speakers.iter().find(|speakers| speakers.len() == count);
        let speakers = speakers.cloned().unwrap_or_else(|| Speaker::usual(count));
        let channel = |i: usize| self.rows[..length].iter().map(|row| row[i]).collect();
        let channels: Vec<Vec<i32>> = (0..count).map(channel).collect();
        Ok(Frame::from_whole(format.sample_rate, &speakers, &channels, 24))
    }
}

/// Computes the two bytes that can be after a part.
fn part_check(content: &[u8]) -> [u8; 2] {
    let mut check = 0xa2u8;
    let mut sum = 0xa9;
    for &byte in content {
        for _ in 0..8 {
            check = check << 1 ^ if check >> 7 == 1 { 0x63 } else { 0 };
        }
        check ^= byte;
        sum ^= byte;
    }
    [sum, check]
}

/// Gives the packets of a `.thd` or `.mlp` file in memory.
///
/// Damaged parts give an error, and then it goes on with the next packet where one can start.
#[derive(Clone, Debug)]
pub struct TrueHdReader<'a> {
    file: &'a [u8],
    parts: Option<usize>,
}

impl<'a> TrueHdReader<'a> {
    /// Reads a file from its start.
    pub fn new(file: &'a [u8]) -> Self {
        TrueHdReader { file, parts: None }
    }
}

impl<'a> Iterator for TrueHdReader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.file.is_empty() {
            return None;
        }
        let error: DecodeError = match Header::read(self.file, self.parts) {
            Ok(header) if header.size <= self.file.len() => {
                if let Some(format) = header.format {
                    self.parts = Some(format.parts);
                }
                let (packet, rest) = self.file.split_at(header.size);
                self.file = rest;
                return Some(Ok(packet));
            }
            Ok(_) => CUT_OFF,
            Err(error) => error,
        };
        // Go on where a packet has a format, which is after its first four bytes.
        let is_start = |i: &usize| {
            is_format(&self.file[i + 4..]) && Header::read(&self.file[*i..], None).is_ok()
        };
        let next = (1..self.file.len().saturating_sub(4)).find(is_start);
        self.file = &self.file[next.unwrap_or(self.file.len())..];
        self.parts = None;
        Some(Err(error))
    }
}
