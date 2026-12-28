//! Monkey's Audio, with the ending `.ape`. This reads files from version 3.80 (1999) to today.
//!
//! Nothing is lost: the samples are the same as before they were compressed.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.ape")?;
//! let ape = audio_tracer::ape::ApeFile::new(&file)?;
//! for frame in ape.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod bits;
mod filter;
mod header;
mod old_filter;

use crate::crc::Crc32;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use bits::{BitReader, RangeDecoder, Size};
use filter::{Limits, Predictor, Weight};
use header::Header;

const DAMAGED: DecodeError = DecodeError::Invalid("a packet of Monkey's Audio is damaged");

/// A `.ape` file in memory.
///
/// It has packets of a few seconds. None needs the one before.
#[derive(Clone, Debug)]
pub struct ApeFile<'a> {
    file: &'a [u8],
    header: Header,
    speakers: Vec<Speaker>,
}

impl<'a> ApeFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let file = header::skip_tags(file);
        let header = Header::read(file)?;
        let speakers = Speaker::usual(header.channels);
        Ok(ApeFile { file, header, speakers })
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
        match self.packet_count() as u64 {
            0 => 0,
            count => {
                (count - 1) * u64::from(self.header.packet_length)
                    + u64::from(self.header.last_length)
            }
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The number of packets.
    pub fn packet_count(&self) -> usize {
        self.header.starts.len()
    }

    /// The number of samples in a packet, for each channel. Only the last one can have less.
    pub fn packet_length(&self) -> u32 {
        self.header.packet_length
    }

    /// Decodes all packets, one after the other. After a damaged one, it goes on with the next.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        (0..self.packet_count()).map(|i| self.decode(i))
    }

    /// Decodes one packet. The first one has the number 0.
    pub fn decode(&self, packet: usize) -> Result<Frame> {
        let header = &self.header;
        let missing = DecodeError::Invalid("there is no such packet in the file");
        let start = *header.starts.get(packet).ok_or(missing)?;
        let is_last = packet + 1 == self.packet_count();
        let end = if is_last { self.file.len() * 8 } else { header.starts[packet + 1] };
        if start >= end || end > self.file.len() * 8 {
            return Err(DecodeError::Invalid("a packet of Monkey's Audio is cut off"));
        }
        // The numbers of 4 bytes are counted from the first packet.
        let base = header.base(start);
        let end = (end.div_ceil(8) + 8).min(self.file.len());
        let bits = || BitReader::new(&self.file[base..end], start - 8 * base);
        let length = if is_last { header.last_length } else { header.packet_length } as usize;

        let channels = match (header.version, header.depth) {
            (..3930, _) => self.decode_old(bits(), length),
            (_, 32) => self.decode_new::<i32>(bits(), length, Limits::Usual),
            (3950.., 24) => self
                .decode_new::<i16>(bits(), length, Limits::Usual)
                .or_else(|_| self.decode_new::<i16>(bits(), length, Limits::Fewer)),
            _ => self.decode_new::<i16>(bits(), length, Limits::Usual),
        }?;
        Ok(Frame::from_whole(header.sample_rate, &self.speakers, &channels, header.depth))
    }

    /// Decodes a packet from before version 3.93. Its channels come one after the other.
    fn decode_old(&self, mut bits: BitReader, length: usize) -> Result<Vec<Vec<i32>>> {
        let header = &self.header;
        let start = Start::read(header, &mut bits)?;
        let mut channels = vec![Vec::new(); header.channels];
        for channel in &mut channels[..start.stored] {
            *channel = match header.version {
                ..=3859 => bits::read_by_mean(&mut bits, length)?,
                3860..=3899 => bits::read_by_sum(&mut bits, length, header.version)?,
                _ => {
                    let mut decoder = RangeDecoder::new(&mut bits, header.version)?;
                    let mut size = Size::START;
                    let mut channel = Vec::new();
                    for _ in 0..length {
                        channel.push(decoder.read(&mut size)? as i32);
                    }
                    decoder.finish()?;
                    channel
                }
            };
            old_filter::apply(channel, header.level, header.version);
        }
        self.finish(start, channels, length)
    }

    fn decode_new<W: Weight>(
        &self,
        mut bits: BitReader,
        length: usize,
        limits: Limits,
    ) -> Result<Vec<Vec<i32>>> {
        let header = &self.header;
        let start = Start::read(header, &mut bits)?;
        let mut decoder = RangeDecoder::new(&mut bits, header.version)?;
        let mut channels = vec![Vec::new(); header.channels];
        let state = || (Size::START, Predictor::<W>::new(header.level, header.version, limits));
        match &mut channels[..start.stored] {
            [first, second] if header.channels == 2 && header.version >= 3950 => {
                let ((mut size, mut filter), (mut second_size, mut second_filter)) =
                    (state(), state());
                let mut last = 0;
                for _ in 0..length {
                    let second_rest = decoder.read(&mut second_size)?;
                    let rest = decoder.read(&mut size)?;
                    let difference = second_filter.apply(second_rest, last);
                    last = filter.apply(rest, difference);
                    first.push(last);
                    second.push(difference);
                }
            }
            channels => {
                let mut states: Vec<_> = channels.iter().map(|_| state()).collect();
                for _ in 0..length {
                    for (channel, (size, filter)) in channels.iter_mut().zip(&mut states) {
                        channel.push(filter.apply(decoder.read(size)?, 0));
                    }
                }
            }
        }
        self.finish(start, channels, length)
    }

    /// Undoes what makes channels that are like each other smaller, and looks if all is right.
    fn finish(
        &self,
        start: Start,
        mut channels: Vec<Vec<i32>>,
        length: usize,
    ) -> Result<Vec<Vec<i32>>> {
        let header = &self.header;
        for channel in &mut channels[start.stored..] {
            channel.resize(length, 0);
        }
        for &pair in header.pairs() {
            if let [first, second] = &mut channels[pair..pair + 2] {
                for (a, b) in first.iter_mut().zip(second) {
                    *a = a.wrapping_sub(*b / 2);
                    *b = b.wrapping_add(*a);
                }
            }
        }
        if !header.has_crc {
            let sizes = channels.iter().flatten().map(|sample| sample.unsigned_abs());
            let sum = sizes.fold(0u32, |sum, size| sum.wrapping_add(size));
            return if sum == start.check { Ok(channels) } else { Err(DAMAGED) };
        }

        let unused = 32 - header.depth;
        let offset = if header.depth == 8 && header.version > 3830 { 128 } else { 0 };
        let mut check = Crc32::new();
        for i in 0..length {
            for channel in &mut channels {
                let stored = channel[i].wrapping_add(offset);
                check.add(&stored.to_le_bytes()[..header.depth as usize / 8]);
                // Samples of 8 bits have no sign in the file.
                let sample = if header.depth == 8 { stored.wrapping_sub(128) } else { stored };
                channel[i] = sample << unused >> unused;
            }
        }
        let check = check.finish();
        if start.check == if header.has_special_packets() { check >> 1 } else { check } {
            Ok(channels)
        } else {
            Err(DAMAGED)
        }
    }
}

/// The start of a packet.
struct Start {
    check: u32,
    /// How many channels are stored. The others are 0.
    stored: usize,
}

impl Start {
    fn read(header: &Header, bits: &mut BitReader) -> Result<Self> {
        let all = header.channels;
        if !header.has_crc {
            let check = bits.rice(30)?;
            return Ok(Start { check, stored: if check == 0 { 0 } else { all } });
        }
        let check = bits.bits(32)?;
        if !header.has_special_packets() || check >> 31 == 0 {
            return Ok(Start { check, stored: all });
        }
        let kind = bits.bits(32)?;
        let stored = match all {
            1 if kind & 1 != 0 => 0,
            2.. if kind & 3 == 3 => 0,
            2 if kind & 4 != 0 => 1,
            _ => all,
        };
        Ok(Start { check: check & !(1 << 31), stored })
    }
}
