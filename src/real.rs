//! RealAudio in `.ra`, `.rm` and `.rmvb` files.
//!
//! The sound can have many formats. [`RealFile`] decodes Cook and AC-3, and gives the packets of the others.
//!
//! ```no_run
//! let file = std::fs::read("calypso.rm")?;
//! let real = audio_tracer::real::RealFile::new(&file)?;
//! for frame in real.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::ac3;
use crate::cook;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// A RealAudio or RealMedia file in memory.
#[derive(Clone, Debug)]
pub struct RealFile<'a> {
    track: Track<'a>,
    /// What the file stores one after the other for this track, and if a group starts there.
    blocks: Vec<(&'a [u8], bool)>,
    speakers: Vec<Speaker>,
}

/// What a file says about a track with sound.
#[derive(Clone, Debug)]
struct Track<'a> {
    codec: [u8; 4],
    sample_rate: u32,
    channels: usize,
    settings: &'a [u8],
    order: Order,
    /// The number of blocks in a group, and their bytes.
    group: usize,
    block: usize,
    /// The bytes of a packet.
    packet: usize,
}

/// In which order the packets are in a group of blocks. Lost blocks leave only small gaps with this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    /// One after the other.
    Usual,
    /// Each block has packets from all parts of the group: `genr`.
    Spread,
    /// The same with whole packets that do not fill the block: `Int4`.
    Int4,
}

const INVALID: DecodeError = DecodeError::Invalid("the head of a RealAudio file is not possible");

/// Reads the head of a file from its start on.
struct Head<'a>(&'a [u8]);

impl<'a> Head<'a> {
    fn bytes(&mut self, count: usize) -> Result<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count).ok_or(INVALID)?;
        self.0 = rest;
        Ok(bytes)
    }

    fn number(&mut self, count: usize) -> Result<usize> {
        Ok(self.bytes(count)?.iter().fold(0, |sum, &byte| sum << 8 | usize::from(byte)))
    }

    /// Text with its length before it.
    fn text(&mut self) -> Result<&'a [u8]> {
        let size = self.number(1)?;
        self.bytes(size)
    }
}

impl<'a> Track<'a> {
    fn cook(&self) -> Result<cook::Decoder> {
        cook::Decoder::new(self.sample_rate, self.channels, self.packet, self.settings)
    }

    /// Reads the head of a RealAudio file, which RealMedia files have inside. Also gives its size.
    fn read(data: &'a [u8]) -> Result<(Self, usize)> {
        let mut head = Head(data);
        if head.bytes(4)? != b".ra\xfd" {
            return Err(DecodeError::Invalid("this is not a RealAudio file"));
        }
        let version = head.number(2)?;
        if version == 3 {
            let size = head.number(2)?;
            let track = Track {
                codec: *b"lpcJ",
                sample_rate: 8000,
                channels: 1,
                settings: &[],
                order: Order::Usual,
                group: 1,
                block: 20,
                packet: 20,
            };
            return Ok((track, 8 + size));
        }
        if !matches!(version, 4 | 5) {
            return Err(DecodeError::Unsupported("this version of RealAudio"));
        }
        head.bytes(12)?;
        let size = 16 + head.number(4)?;
        head.bytes(2)?;
        let own_packet = head.number(4)?;
        head.bytes(12)?;
        let group = head.number(2)?;
        let block = head.number(2)?;
        let small_packet = head.number(2)?;
        head.bytes(if version == 5 { 8 } else { 2 })?;
        let sample_rate = head.number(2)? as u32;
        head.bytes(4)?;
        let channels = head.number(2)?;
        let (order, codec) = if version == 5 {
            (head.bytes(4)?, head.bytes(4)?)
        } else {
            (head.text()?, head.text()?)
        };
        let codec = codec.try_into().map_err(|_| INVALID)?;
        let (order, packet) = match order {
            b"genr" => (Order::Spread, small_packet),
            b"Int4" => (Order::Int4, own_packet),
            // The packets of these formats say their size
            b"vbrs" | b"vbrf" => (Order::Usual, 1),
            _ => (Order::Usual, block),
        };
        let settings = if matches!(&codec, b"cook" | b"atrc" | b"sipr" | b"raac" | b"racp") {
            head.bytes(if version == 5 { 4 } else { 3 })?;
            let size = head.number(4)?;
            head.bytes(size)?
        } else {
            &[]
        };
        let is_possible = match order {
            Order::Usual => true,
            Order::Spread => packet > 0 && block.is_multiple_of(packet),
            Order::Int4 => packet > 0 && packet * group <= 2 * block && group.is_multiple_of(2),
        };
        if sample_rate == 0 || channels == 0 || group == 0 || block == 0 || !is_possible {
            return Err(INVALID);
        }
        let group = if order == Order::Usual { 1 } else { group };
        Ok((Track { codec, sample_rate, channels, settings, order, group, block, packet }, size))
    }

    /// Takes the packets out of a group of blocks. Those that are not complete give an error.
    fn packets(&self, blocks: &[&[u8]]) -> Vec<Result<Vec<u8>>> {
        let (group, size) = (self.group, self.packet);
        let missing = || DecodeError::Invalid("a part of a RealAudio file is missing");
        let part = |block: usize, place: usize, size: usize| -> Result<Vec<u8>> {
            let block = blocks.get(block).ok_or(missing())?;
            Ok(block.get(place * size..(place + 1) * size).ok_or(missing())?.to_vec())
        };
        match self.order {
            Order::Usual => vec![part(0, 0, blocks[0].len())],
            Order::Spread => {
                // First those of the even blocks, and then those of the odd ones
                let even = group.div_ceil(2);
                let block = |i: usize| if i < even { 2 * i } else { 2 * (i - even) + 1 };
                let places = self.block / size;
                (0..group * places).map(|i| part(block(i % group), i / group, size)).collect()
            }
            Order::Int4 => {
                // Each place of a block has a packet that is two blocks long after the one before
                let places = group / 2;
                let whole = 2 * self.block / size;
                let mut packets = Vec::new();
                for place in 0..places {
                    for block in 0..group.min(whole) {
                        packets.push(part(block, place, size));
                    }
                }
                packets
            }
        }
    }
}

/// A track of a RealMedia file: the number of its packets, and its place among those with the same number.
type Number = (usize, Option<usize>);

/// All tracks with sound, and the packets of the file.
type Content<'a> = (Vec<(Number, Track<'a>)>, &'a [u8]);

/// Finds the tracks of a file.
fn tracks_of(file: &[u8]) -> Result<Content<'_>> {
    let mut tracks = Vec::new();
    let mut rest = Head(file);
    loop {
        let name = rest.bytes(4)?;
        let size = rest.number(4)?;
        if name == b"DATA" {
            return Ok((tracks, rest.0));
        }
        let mut chunk = Head(rest.bytes(size.checked_sub(8).ok_or(INVALID)?)?);
        if name != b"MDPR" {
            continue;
        }
        chunk.bytes(2)?;
        let number = chunk.number(2)?;
        chunk.bytes(28)?;
        chunk.text()?;
        chunk.text()?;
        let size = chunk.number(4)?;
        let mut content = Head(chunk.0.get(..size).unwrap_or(chunk.0));
        if content.0.starts_with(b".ra\xfd") {
            tracks.push(((number, None), Track::read(content.0)?.0));
        } else if content.0.starts_with(b"MLTI") {
            // The same sound with more than one bitrate
            content.bytes(4)?;
            let rules = content.number(2)?;
            content.bytes(2 * rules)?;
            for i in 0..content.number(2)? {
                let size = content.number(4)?;
                let content = content.bytes(size)?;
                if content.starts_with(b".ra\xfd") {
                    tracks.push(((number, Some(i)), Track::read(content)?.0));
                }
            }
        }
    }
}

/// How many tracks with sound a file has. The same sound with another bitrate is a track of its own.
pub fn tracks(file: &[u8]) -> Result<usize> {
    if file.starts_with(b".ra\xfd") {
        return Ok(1);
    }
    Ok(tracks_of(file)?.0.len())
}

impl<'a> RealFile<'a> {
    /// Reads a file and takes its first track with sound.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        Self::with_track(file, 0)
    }

    /// Takes another track, where 0 is the first one.
    pub fn with_track(file: &'a [u8], track: usize) -> Result<Self> {
        let no_track = DecodeError::Unsupported("a RealAudio file without this track of sound");
        let (track, blocks) = if file.starts_with(b".RMF") {
            let (mut tracks, packets) = tracks_of(file)?;
            if track >= tracks.len() {
                return Err(no_track);
            }
            let (number, track) = tracks.swap_remove(track);
            (track, blocks_of(packets, number))
        } else {
            let (own, size) = Track::read(file)?;
            if track > 0 {
                return Err(no_track);
            }
            let blocks = file.get(size..).unwrap_or(&[]).chunks(own.block).enumerate();
            let blocks = blocks.map(|(i, block)| (block, i % own.group == 0)).collect();
            (own, blocks)
        };
        let speakers = match &track.codec {
            b"cook" => track.cook()?.speakers().to_vec(),
            _ => Speaker::usual(track.channels),
        };
        Ok(RealFile { track, blocks, speakers })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.track.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Four letters for the format of the sound: `cook`, `dnet` for AC-3, `sipr`, `28_8`, `lpcJ` for the one
    /// with 14.4 kbit/s, `atrc` for ATRAC3, or `raac` and `racp` for AAC.
    pub fn codec(&self) -> &[u8; 4] {
        &self.track.codec
    }

    /// What the decoder of the format needs to know. Not all formats have this.
    pub fn settings(&self) -> &'a [u8] {
        self.track.settings
    }

    /// The packets in their right order. Those of Sipr are whole blocks, as they are stored.
    pub fn packets(&self) -> impl Iterator<Item = Result<Vec<u8>>> + '_ {
        let mut rest = &self.blocks[..];
        let groups = std::iter::from_fn(move || {
            let (_, others) = rest.split_first()?;
            let others = &others[..others.len().min(self.track.group - 1)];
            // A group is shorter if blocks are missing
            let size = 1 + others.iter().position(|block| block.1).unwrap_or(others.len());
            let (group, after) = rest.split_at(size);
            rest = after;
            Some(group.iter().map(|block| block.0).collect::<Vec<_>>())
        });
        groups.flat_map(|group| self.track.packets(&group))
    }

    /// Decodes all packets. After a damaged one, it goes on with the next.
    ///
    /// If the format is one of those that it can not decode, there is only an error.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let (decoder, error) = match &self.track.codec {
            b"cook" => match self.track.cook() {
                Ok(decoder) => (Some(AnyDecoder::Cook(Box::new(decoder))), None),
                Err(error) => (None, Some(error)),
            },
            b"dnet" => (Some(AnyDecoder::Ac3(Box::default())), None),
            _ => (None, Some(DecodeError::Unsupported("this kind of sound in a RealAudio file"))),
        };
        let mut is_first = true;
        let frames = decoder.into_iter().flat_map(move |mut decoder| {
            self.packets().flat_map(move |packet| match packet {
                Ok(packet) => decoder.decode(packet),
                Err(error) => vec![Err(error)],
            })
        });
        // The first packet of Cook only fades in
        let is_cook = &self.track.codec == b"cook";
        let frames = frames
            .filter(move |frame| !(frame.is_ok() && is_cook && std::mem::take(&mut is_first)));
        error.map(Err).into_iter().chain(frames)
    }
}

/// The decoders for the formats in these files.
enum AnyDecoder {
    Cook(Box<cook::Decoder>),
    Ac3(Box<ac3::Decoder>),
}

impl AnyDecoder {
    fn decode(&mut self, mut packet: Vec<u8>) -> Vec<Result<Frame>> {
        match self {
            AnyDecoder::Cook(decoder) => vec![decoder.decode(&packet)],
            AnyDecoder::Ac3(decoder) => {
                packet.chunks_exact_mut(2).for_each(|pair| pair.reverse());
                ac3::Ac3Reader::new(&packet).map(|packet| decoder.decode(packet?)).collect()
            }
        }
    }
}

/// Takes what belongs to a track out of the packets of a file.
fn blocks_of(packets: &[u8], wanted: Number) -> Vec<(&[u8], bool)> {
    let mut blocks = Vec::new();
    let mut rest = Head(packets);
    // The number of packets, and where more of them start
    let _ = rest.bytes(10);
    while let Ok(version @ 0..=1) = rest.number(2) {
        let Ok(size) = rest.number(2) else { break };
        let Some(size) = size.checked_sub(4) else { break };
        let packet = rest.0.get(..size).unwrap_or(rest.0);
        rest.0 = &rest.0[packet.len()..];
        let mut packet = Head(packet);
        let Ok(number) = packet.number(2) else { break };
        let _ = packet.bytes(4);
        let (Ok(part), Ok(flags)) = (packet.number(1), packet.number(version + 1)) else { break };
        let part = wanted.1.map(|_| (part >> 1).saturating_sub(1));
        if (number, part) == wanted && !packet.0.is_empty() {
            blocks.push((packet.0, flags & 2 > 0));
        }
    }
    blocks
}
