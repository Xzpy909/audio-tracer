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

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{from_whole, Frame, Speaker};
use crate::objects::metadata::{read_parts, Metadata, PLACES};
use crate::objects::scene::Scene;
use channels::{read_part, Part, Rows, CHANNELS};
pub(crate) use header::old_speakers;
use header::{is_format, Format, Header, CUT_OFF, DAMAGED, NO_START};

/// Decodes the packets of a stream, one after the other.
///
/// Streams with Dolby Atmos give the channels that every decoder can play, up to 7.1. With
/// [`set_objects`](Self::set_objects), they give the objects instead.
///
/// Only some packets have all that is needed to start. The packets before the first one of them
/// give an error, also after a damaged packet.
#[derive(Clone, Debug)]
pub struct Decoder {
    format: Option<Format>,
    parts: [Option<Part>; 4],
    rows: Box<Rows>,
    objects: bool,
    scene: Option<Scene>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder {
            format: None,
            parts: [const { None }; 4],
            rows: Box::new([[0; CHANNELS]; 160]),
            objects: false,
            scene: None,
        }
    }

    /// Whether to give the [`objects`](crate::objects) of Dolby Atmos. This is off at first.
    ///
    /// If it is on, the channels of a frame only have what is for speakers, often just the low
    /// frequencies. The first packets of a stream do not say where the objects are, so their frames
    /// have the normal channels and no objects. So do all frames of streams without objects.
    ///
    /// This also does the same as [`reset`](Self::reset).
    pub fn set_objects(&mut self, objects: bool) {
        self.objects = objects;
        self.reset();
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.format = None;
        self.parts = [const { None }; 4];
        self.scene = None;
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

        let mut uses_objects = self.objects && format.used_for_objects != 0;
        if uses_objects && format.has_places {
            let end = header.parts.last().map_or(0, |part| part.end);
            if let Some(places) = read_places(&packet[end..header.size])? {
                if !self.scene.as_ref().is_some_and(|scene| scene.has_uses(&places.0.uses)) {
                    self.scene = Some(Scene::new(&places.0.uses));
                }
                self.scene.as_mut().unwrap().add(&places.0, places.1);
            }
        }
        // The places come a few packets after the start. The normal channels are for the time before.
        uses_objects &= self.scene.is_some();
        let mut used = if uses_objects { 0 } else { format.used };
        if self.objects {
            used |= format.used_for_objects;
        }
        let last = if uses_objects { 3 } else { format.used.ilog2() as usize };

        let mut result = (0, 0);
        let mut channels = Vec::new();
        for (i, part) in header.parts.iter().enumerate() {
            if used >> i & 1 == 0 {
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
            if i > last {
                // Only for the packets after this one
                read_part(data, state, &mut self.rows, format.samples, true)?;
                continue;
            }
            // The matrices of the last part change the rows, but the parts after it need them.
            let before = (i == last && used >> last > 1).then(|| self.rows.clone());
            result = read_part(data, state, &mut self.rows, format.samples, i == last)?;
            if i == last {
                let (count, length) = result;
                let channel = |i: usize| self.rows[..length].iter().map(|row| row[i]).collect();
                channels = (0..count).map(channel).collect::<Vec<Vec<i32>>>();
            }
            if let Some(before) = before {
                self.rows = before;
            }
        }

        if let Some(scene) = self.scene.as_mut().filter(|_| uses_objects) {
            let sounds = channels.iter().map(|channel| from_whole(channel, 24)).collect();
            return scene.build(format.sample_rate, sounds);
        }
        let speakers = format.speakers.iter().find(|speakers| speakers.len() == result.0);
        let speakers = speakers.cloned().unwrap_or_else(|| Speaker::usual(result.0));
        Ok(Frame::from_whole(format.sample_rate, &speakers, &channels, 24))
    }
}

/// Reads where the objects are from what is after the parts, and how many samples later it counts.
fn read_places(data: &[u8]) -> Result<Option<(Metadata, usize)>> {
    let mut bits = BitReader::new(data);
    // There can be nothing, or only zeros.
    if data.len() < 4 || bits.bits(16)? == 0 {
        return Ok(None);
    }
    bits.skip(4)?;
    let size = bits.size(12)?;
    let content = data.get(4..4 + size).ok_or(DAMAGED)?;
    for part in read_parts(content)? {
        if part.kind == PLACES {
            return Ok(Some((Metadata::read(part.bits)?, part.start)));
        }
    }
    Ok(None)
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
