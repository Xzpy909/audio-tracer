//! The samples without compression in DVDs and Blu-ray discs, also known as LPCM.
//!
//! DVD-Audio discs have AOB files, which [`AobFile`](crate::aob::AobFile) reads.
//!
//! The packets have a few bytes with settings before the samples, and both kinds of discs have
//! their own order of bytes and channels. The packets come from a demuxer.
//!
//! ```
//! use audio_tracer::lpcm::{decode_blu_ray, DvdDecoder};
//!
//! let mut decoder = DvdDecoder::new();
//! let frame = decoder.decode(&[0x00, 0x01, 0x80, 0x40, 0x00, 0x80, 0x00, 0, 0, 0, 0])?;
//! assert_eq!(frame.channels(), [[0.5, 0.0], [-1.0, 0.0]]);
//!
//! let frame = decode_blu_ray(&[0x00, 0x04, 0x31, 0x40, 0x40, 0x00, 0x80, 0x00])?;
//! assert_eq!(frame.channels(), [[0.5], [-1.0]]);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

use crate::bits::TOO_SHORT;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::truehd::old_speakers;

const NO_DEPTH: DecodeError = DecodeError::Invalid("the LPCM samples have no known size");
const NO_RATE: DecodeError = DecodeError::Invalid("the LPCM samples have no known sample rate");

/// Decodes the packets of a DVD with video, one after the other.
///
/// DVD-Audio has other packets, which are for [`DvdAudioDecoder`].
#[derive(Clone, Debug, Default)]
pub struct DvdDecoder {
    format: Option<DvdFormat>,
    /// The start of a group of samples that goes on in the next packet. Discs do not have this, but
    /// files from some programs do.
    rest: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DvdFormat {
    /// The bits of a sample: 16, 20 or 24.
    depth: usize,
    sample_rate: u32,
    channels: usize,
}

/// The bytes before the samples in a packet of a DVD.
const DVD_HEADER: usize = 3;

impl DvdDecoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.rest.clear();
    }

    /// Decodes a packet.
    ///
    /// It starts with the three bytes for the settings: the number of the frame, the format, and the
    /// loudness. In the file there are four other bytes before them, which many demuxers leave out:
    /// the number of the stream (0xa0 to 0xa7), the number of frames, and the place of the first one.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let (header, data) = packet.split_at_checked(DVD_HEADER).ok_or(TOO_SHORT)?;
        let format = DvdFormat::read(header[1])?;
        if self.format != Some(format) {
            self.format = Some(format);
            self.rest.clear();
        }
        self.rest.extend(data);
        let groups = self.rest.chunks_exact(format.group());
        let used = self.rest.len() - groups.remainder().len();
        let channels = format.samples(groups);
        self.rest.drain(..used);
        let speakers = Speaker::usual(format.channels);
        Ok(Frame::from_whole(format.sample_rate, &speakers, &channels, 24))
    }
}

impl DvdFormat {
    fn read(byte: u8) -> Result<Self> {
        Ok(DvdFormat {
            depth: *[16, 20, 24].get(usize::from(byte >> 6)).ok_or(NO_DEPTH)?,
            // Discs only have the first two.
            sample_rate: [48000, 96000, 44100, 32000][usize::from(byte >> 4 & 3)],
            channels: usize::from(byte & 7) + 1,
        })
    }

    /// The bytes of a group, which has two samples of each channel.
    fn group(&self) -> usize {
        2 * self.channels * self.depth / 8
    }

    /// Reads groups of samples, and makes 24 bits from each sample.
    ///
    /// A group starts with the upper 16 bits of all of its samples. The lower bits of all of them
    /// come after that, in the same order.
    fn samples<'a>(&self, groups: impl ExactSizeIterator<Item = &'a [u8]>) -> Vec<Vec<i32>> {
        let mut channels = vec![Vec::with_capacity(2 * groups.len()); self.channels];
        for group in groups {
            let (upper, lower) = group.split_at(4 * self.channels);
            for (i, upper) in upper.chunks_exact(2).enumerate() {
                let lower = match self.depth {
                    16 => 0,
                    20 if i % 2 == 0 => lower[i / 2] & 0xf0,
                    20 => lower[i / 2] << 4,
                    _ => lower[i],
                };
                let sample = i32::from_be_bytes([upper[0], upper[1], lower, 0]) >> 8;
                channels[i % self.channels].push(sample);
            }
        }
        channels
    }
}

/// Decodes the packets of a DVD-Audio disc, one after the other.
#[derive(Clone, Debug, Default)]
pub struct DvdAudioDecoder {
    format: Option<DvdAudioFormat>,
    /// The start of a group of samples that goes on in the next packet.
    rest: Vec<u8>,
}

/// The channels are in two parts, and the second one can have fewer bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DvdAudioFormat {
    parts: [DvdFormat; 2],
    /// The number for the speakers.
    speakers: usize,
}

impl DvdAudioDecoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.rest.clear();
    }

    /// Decodes a packet. It starts with the number of the stream, which is 0xa0.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let &[0xa0, _, a, b, ref after @ ..] = packet else {
            return Err(DecodeError::Invalid("this is not a packet with LPCM of DVD-Audio"));
        };
        let size = usize::from(u16::from_be_bytes([a, b]));
        let (head, data) = after.split_at_checked(size).ok_or(TOO_SHORT)?;
        let &[_, _, _, depths, rates, _, speakers, ..] = head else { return Err(TOO_SHORT) };
        let format = DvdAudioFormat::read(depths, rates, speakers.into())?;
        if self.format != Some(format) {
            self.format = Some(format);
            self.rest.clear();
        }
        self.rest.extend(data);
        let first = format.parts[0].group();
        let groups = self.rest.chunks_exact(first + format.parts[1].group());
        let used = self.rest.len() - groups.remainder().len();
        let mut channels = format.parts[0].samples(groups.clone().map(|group| &group[..first]));
        channels.extend(format.parts[1].samples(groups.map(|group| &group[first..])));
        self.rest.drain(..used);
        let speakers = old_speakers(format.speakers);
        Ok(Frame::from_whole(format.parts[0].sample_rate, &speakers, &channels, 24))
    }
}

impl DvdAudioFormat {
    fn read(depths: u8, rates: u8, speakers: usize) -> Result<Self> {
        let count = old_speakers(speakers).len();
        if count == 0 {
            return Err(DecodeError::Invalid("the LPCM channels have no known order"));
        }
        let first = match speakers {
            0 => 1,
            13..=17 => 3,
            18..=20 => 4,
            _ => 2,
        };
        let part = |channels, depth: u8, rate: u8| {
            let sample_rate = match rate {
                0 => 48000,
                1 => 96000,
                2 => 192_000,
                8 => 44100,
                9 => 88200,
                10 => 176_400,
                _ => return Err(NO_RATE),
            };
            let depth = *[16, 20, 24].get(usize::from(depth)).ok_or(NO_DEPTH)?;
            Ok(DvdFormat { depth, sample_rate, channels })
        };
        let main = part(first, depths >> 4, rates >> 4)?;
        let more = match count - first {
            0 => DvdFormat { channels: 0, ..main },
            more => part(more, depths & 15, rates & 15)?,
        };
        if main.sample_rate != more.sample_rate {
            return Err(DecodeError::Unsupported("LPCM channels with different sample rates"));
        }
        Ok(DvdAudioFormat { parts: [main, more], speakers })
    }
}

/// The bytes before the samples in a packet of a Blu-ray disc.
const BLU_RAY_HEADER: usize = 4;

/// Decodes a packet of a Blu-ray disc. Some cameras have the same packets in their files.
///
/// It starts with four bytes for the settings: the size of the samples, and the format. Packets do not
/// need each other, so there is no decoder to keep.
pub fn decode_blu_ray(packet: &[u8]) -> Result<Frame> {
    let (header, data) = packet.split_at_checked(BLU_RAY_HEADER).ok_or(TOO_SHORT)?;
    let size = usize::from(u16::from_be_bytes([header[0], header[1]]));
    let data = data.get(..size).ok_or(TOO_SHORT)?;
    let speakers = blu_ray_speakers(header[2] >> 4)?;
    let sample_rate = match header[2] & 15 {
        1 => 48000,
        4 => 96000,
        5 => 192_000,
        _ => return Err(NO_RATE),
    };
    let bytes = match header[3] >> 6 {
        1 => 2,
        // 20 bits have four empty ones after them.
        2 | 3 => 3,
        _ => return Err(NO_DEPTH),
    };
    // There is an empty channel at the end if their number is odd.
    let block = bytes * speakers.len().next_multiple_of(2);
    let blocks = data.chunks_exact(block);
    let mut channels = vec![Vec::with_capacity(blocks.len()); speakers.len()];
    for block in blocks {
        for (channel, sample) in channels.iter_mut().zip(block.chunks_exact(bytes)) {
            let lower = sample.get(2).copied().unwrap_or(0);
            channel.push(i32::from_be_bytes([sample[0], sample[1], lower, 0]) >> 8);
        }
    }
    Ok(Frame::from_whole(sample_rate, speakers, &channels, 24))
}

/// The speakers in the order of their channels.
fn blu_ray_speakers(number: u8) -> Result<&'static [Speaker]> {
    use Speaker::*;
    Ok(match number {
        1 => &[FrontCenter],
        3 => &[FrontLeft, FrontRight],
        4 => &[FrontLeft, FrontRight, FrontCenter],
        5 => &[FrontLeft, FrontRight, BackCenter],
        6 => &[FrontLeft, FrontRight, FrontCenter, BackCenter],
        7 => &[FrontLeft, FrontRight, SideLeft, SideRight],
        8 => &[FrontLeft, FrontRight, FrontCenter, SideLeft, SideRight],
        9 => &[FrontLeft, FrontRight, FrontCenter, SideLeft, SideRight, LowFrequency],
        10 => &[FrontLeft, FrontRight, FrontCenter, SideLeft, BackLeft, BackRight, SideRight],
        11 => &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            SideLeft,
            BackLeft,
            BackRight,
            SideRight,
            LowFrequency,
        ],
        _ => return Err(DecodeError::Invalid("the LPCM channels have no known order")),
    })
}
