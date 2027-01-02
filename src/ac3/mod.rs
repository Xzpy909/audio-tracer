//! AC-3 and E-AC-3, also known as Dolby Digital and Dolby Digital Plus.
//!
//! [`Ac3Reader`] finds the packets of `.ac3` and `.eac3` files. For Matroska and MP4 they come from
//! a demuxer. The decoder needs no settings.
//!
//! ```no_run
//! use audio_tracer::ac3::{Ac3Reader, Decoder};
//!
//! let file = std::fs::read("moonforge.ac3")?;
//! let mut decoder = Decoder::new();
//! for packet in Ac3Reader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod allocation;
mod codebooks;
mod extension;
pub(crate) mod filter_bank;
mod header;
mod mantissas;
mod object_tables;
mod objects;
mod stream;
mod tables;
mod transform;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use header::{Header, Kind, SHORTEST};
use objects::{find_extra, Objects};
use stream::Stream;

/// Decodes the packets of a stream, one after the other.
///
/// Both formats can be used, also in the same stream. Streams with Dolby Atmos give the 5.1 or 7.1
/// channels that every decoder can play. With [`set_objects`](Self::set_objects), they give the objects
/// instead.
#[derive(Clone, Debug)]
pub struct Decoder {
    main: Stream,
    /// For more than six channels.
    more: Vec<Stream>,
    compress: bool,
    has_objects: bool,
    objects: Option<Objects>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

const NO_FRAME: DecodeError = DecodeError::Invalid("an AC-3 packet has no frame");
const CUT_OFF: DecodeError = DecodeError::Invalid("an AC-3 frame is cut off");

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder {
            main: Stream::new(),
            more: Vec::new(),
            compress: true,
            has_objects: false,
            objects: None,
        }
    }

    /// Whether to change the loudness as the stream says, which makes loud parts more quiet and
    /// quiet parts louder. The format asks for this, so it is on at the start.
    pub fn set_compression(&mut self, on: bool) {
        self.compress = on;
    }

    /// Whether to give the [`objects`](crate::objects) of Dolby Atmos. This is off at first.
    ///
    /// If it is on, the channels of a frame only have what is for speakers, often just the low
    /// frequencies. Streams without objects are not changed.
    ///
    /// The filters for this make all sounds 1217 samples later than they are without objects.
    ///
    /// This also does the same as [`reset`](Self::reset).
    pub fn set_objects(&mut self, objects: bool) {
        self.has_objects = objects;
        self.reset();
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        let Decoder { compress, has_objects, .. } = *self;
        *self = Decoder { compress, has_objects, ..Decoder::new() };
    }

    /// Decodes a packet. It mostly gives 1536 samples for each channel.
    ///
    /// The first frame only fades in, because every frame overlaps with the one before. If a
    /// packet has several programs, only the first one is decoded.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let (frame, dependents) = self.decode_channels(packet)?;
        if !self.has_objects {
            return Ok(frame);
        }
        for stream in std::iter::once(&self.main).chain(&self.more[..dependents]) {
            let (data, starts) = &stream.extra;
            if let Some(extra) = find_extra(data, starts)? {
                return Objects::run(&mut self.objects, frame, Some(extra));
            }
        }
        Objects::run(&mut self.objects, frame, None)
    }

    /// Decodes a packet without objects, and gives how many streams of `more` it used.
    fn decode_channels(&mut self, packet: &[u8]) -> Result<(Frame, usize)> {
        let mut rate = 0;
        let mut speakers: Vec<Speaker> = Vec::new();
        let mut channels: Vec<Vec<f32>> = Vec::new();
        // The channels of the last independent frame, and how many frames belong to it
        let mut current: Vec<(Speaker, Vec<f32>)> = Vec::new();
        let mut dependents = None;
        let mut join = |current: &mut Vec<(Speaker, Vec<f32>)>| {
            if current.is_empty() {
                return Ok(());
            }
            let parts = std::mem::take(current).into_iter();
            if speakers.is_empty() {
                (speakers, channels) = parts.unzip();
            } else if parts.clone().map(|part| part.0).eq(speakers.iter().copied()) {
                channels.iter_mut().zip(parts).for_each(|(all, part)| all.extend(part.1));
            } else {
                return Err(DecodeError::Invalid("the channels change within an AC-3 packet"));
            }
            Ok(())
        };

        let mut rest = packet;
        while rest.len() >= SHORTEST && (rest[..2] == [0x0b, 0x77] || rate == 0) {
            let mut bits = BitReader::new(rest);
            let header = Header::read(&mut bits)?;
            let (data, after) = rest.split_at_checked(header.size).ok_or(CUT_OFF)?;
            rest = after;
            let start = bits.position();
            let mut bits = BitReader::new(data);
            bits.skip(start)?;
            if header.kind != Kind::Dependent {
                dependents = (header.number == 0).then_some(0);
            }
            let Some(count) = &mut dependents else { continue };
            if header.kind == Kind::Dependent {
                if current.is_empty() {
                    return Err(NO_FRAME);
                }
                if self.more.len() == *count {
                    self.more.push(Stream::new());
                }
                let decoded = self.more[*count].decode(&header, &mut bits, self.compress)?;
                *count += 1;
                for (speaker, samples) in header.speakers()?.into_iter().zip(decoded) {
                    if samples.len() != current[0].1.len() {
                        return Err(DecodeError::Invalid("E-AC-3 channels have different sizes"));
                    }
                    let same = current.iter_mut().find(|part| part.0 == speaker);
                    match same.filter(|_| speaker != Speaker::Unknown) {
                        Some(part) => part.1 = samples,
                        None => current.push((speaker, samples)),
                    }
                }
            } else {
                join(&mut current)?;
                if rate != 0 && rate != header.sample_rate {
                    return Err(DecodeError::Invalid("the rate changes within an AC-3 packet"));
                }
                rate = header.sample_rate;
                let decoded = self.main.decode(&header, &mut bits, self.compress)?;
                current = header.speakers()?.into_iter().zip(decoded).collect();
            }
        }
        join(&mut current)?;
        if speakers.is_empty() {
            return Err(NO_FRAME);
        }
        Ok((Frame::new(rate, &speakers, channels), dependents.unwrap_or(0)))
    }
}

/// Gives the packets of an `.ac3` or `.eac3` file in memory.
///
/// Damaged parts give an error, and then it goes on with the next packet.
#[derive(Clone, Debug)]
pub struct Ac3Reader<'a> {
    file: &'a [u8],
}

impl<'a> Ac3Reader<'a> {
    /// Reads a file from its start.
    pub fn new(file: &'a [u8]) -> Self {
        Ac3Reader { file }
    }
}

impl<'a> Iterator for Ac3Reader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // A packet has one independent frame of the first program, and all others that follow it.
        let mut size = 0;
        let mut error = None;
        while let Some(rest) = self.file.get(size..).filter(|rest| rest.len() >= SHORTEST) {
            let header = match Header::read(&mut BitReader::new(rest)) {
                Ok(header) if header.size <= rest.len() => header,
                Ok(_) => {
                    error = Some(CUT_OFF);
                    break;
                }
                Err(what) => {
                    error = Some(what);
                    break;
                }
            };
            if size > 0 && header.kind != Kind::Dependent && header.number == 0 {
                break;
            }
            size += header.size;
        }
        if size > 0 {
            let (packet, rest) = self.file.split_at(size);
            self.file = rest;
            return Some(Ok(packet));
        }
        // Go on with the next place that looks like a frame.
        let error = error?;
        let next = self.file[1..].windows(2).position(|bytes| bytes == [0x0b, 0x77]);
        self.file = next.map_or(&[], |next| &self.file[next + 1..]);
        Some(Err(error))
    }
}
