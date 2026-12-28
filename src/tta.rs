//! TTA, also known as True Audio.
//!
//! [`TtaFile`] plays a whole file. For Matroska, a demuxer gives the packets for [`Decoder`], and the
//! start of a TTA file as the settings.
//!
//! Nothing is lost: the samples are the same as before they were compressed.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.tta")?;
//! let tta = audio_tracer::tta::TtaFile::new(&file)?;
//! for frame in tta.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::crc::crc32;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::low_bits::BitReader;
use crate::tags::skip_id3;

const HEADER_SIZE: usize = 22;
const DAMAGED: DecodeError = DecodeError::Invalid("a TTA packet is damaged");

/// What the start of a file says.
#[derive(Clone, Copy, Debug)]
struct Header {
    is_locked: bool,
    channels: usize,
    /// The bytes of a sample.
    bytes: u32,
    sample_rate: u32,
    /// The samples in the file, for each channel.
    length: u32,
}

impl Header {
    fn read(data: &[u8]) -> Result<Self> {
        let header: &[u8; HEADER_SIZE] =
            data.first_chunk().ok_or(DecodeError::Invalid("this is not TTA"))?;
        let short = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
        let long = |at: usize| u32::from_le_bytes(std::array::from_fn(|i| header[at + i]));
        if &header[..4] != b"TTA1" {
            return Err(DecodeError::Invalid("this is not TTA"));
        }
        if long(18) != crc32(&header[..18]) {
            return Err(DecodeError::Invalid("the start of a TTA file is damaged"));
        }
        let is_locked = match short(4) {
            1 => false,
            2 => true,
            _ => return Err(DecodeError::Unsupported("this kind of samples in TTA")),
        };
        let (channels, depth) = (usize::from(short(6)), u32::from(short(8)));
        let (sample_rate, length) = (long(10), long(14));
        if !(1..=24).contains(&depth) {
            return Err(DecodeError::Unsupported("TTA samples of this size"));
        }
        if channels == 0 || !(1..1 << 23).contains(&sample_rate) {
            return Err(DecodeError::Invalid("the settings of a TTA file are not possible"));
        }
        Ok(Header { is_locked, channels, bytes: depth.div_ceil(8), sample_rate, length })
    }

    /// The samples of a packet for each channel. Only the last one can have less.
    fn packet_length(&self) -> u32 {
        (u64::from(self.sample_rate) * 256 / 245) as u32
    }

    /// The samples of the last packet.
    fn last_length(&self) -> u32 {
        match self.length % self.packet_length() {
            0 => self.packet_length(),
            rest => rest,
        }
    }
}

/// A `.tta` file in memory.
#[derive(Clone, Debug)]
pub struct TtaFile<'a> {
    head: &'a [u8],
    header: Header,
    speakers: Vec<Speaker>,
    /// The size of each packet, as 4 bytes.
    sizes: &'a [u8],
    data: &'a [u8],
}

impl<'a> TtaFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let file = skip_id3(file);
        let header = Header::read(file)?;
        let (head, rest) = file.split_at(HEADER_SIZE);
        let count = header.length.div_ceil(header.packet_length()) as usize;
        let split = rest.split_at_checked(4 * count);
        let split = split.and_then(|(sizes, rest)| Some((sizes, rest.split_first_chunk()?)));
        let (sizes, (check, data)) =
            split.ok_or(DecodeError::Invalid("the start of a TTA file is cut off"))?;
        if crc32(sizes) != u32::from_le_bytes(*check) {
            return Err(DecodeError::Invalid("the list of packets in a TTA file is damaged"));
        }
        let speakers = Speaker::usual(header.channels);
        Ok(TtaFile { head, header, speakers, sizes, data })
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
        self.header.length.into()
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.header.length == 0
    }

    /// Decodes all packets. After a damaged one, it goes on with the next.
    ///
    /// If the file has a password, there is only an error. Such a file needs
    /// [`decoder_with_password`](Self::decoder_with_password) and [`packets`](Self::packets).
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let (mut decoder, error) = match self.decoder() {
            Ok(decoder) => (Some(decoder), None),
            Err(error) => (None, Some(Err(error))),
        };
        let packets = self.packets();
        let frames = packets.map_while(move |packet| {
            let decoder = decoder.as_mut()?;
            Some(packet.and_then(|packet| decoder.decode(packet)))
        });
        error.into_iter().chain(frames)
    }

    /// Makes a decoder for the packets.
    pub fn decoder(&self) -> Result<Decoder> {
        Decoder::new(self.head)
    }

    /// Makes a decoder for the packets of a file with a password.
    pub fn decoder_with_password(&self, password: &[u8]) -> Result<Decoder> {
        Decoder::with_password(self.head, password)
    }

    /// The packets. Each one has about 1.04 seconds of sound, and none needs the one before.
    ///
    /// If the file is cut off, the first missing packet gives an error, and it is the last one.
    pub fn packets(&self) -> impl Iterator<Item = Result<&'a [u8]>> + use<'a> {
        let mut rest = Some(self.data);
        self.sizes.chunks_exact(4).map_while(move |size| {
            let size = u32::from_le_bytes(size.try_into().unwrap()) as usize;
            let packet;
            (packet, rest) = match rest?.split_at_checked(size) {
                Some((packet, rest)) => (Ok(packet), Some(rest)),
                None => (Err(DecodeError::Invalid("a TTA packet is cut off")), None),
            };
            Some(packet)
        })
    }
}

/// Decodes the packets of a stream. No packet needs the one before.
#[derive(Clone, Debug)]
pub struct Decoder {
    header: Header,
    speakers: Vec<Speaker>,
    /// The factors of the filter at the start of a packet. They come from the password.
    factors: [i32; 8],
}

impl Decoder {
    /// Makes a decoder from the first 22 bytes of a file.
    pub fn new(head: &[u8]) -> Result<Self> {
        let header = Header::read(head)?;
        if header.is_locked {
            return Err(DecodeError::Unsupported("a TTA file with a password, without it"));
        }
        let speakers = Speaker::usual(header.channels);
        Ok(Decoder { header, speakers, factors: [0; 8] })
    }

    /// Makes a decoder for a file with a password.
    ///
    /// The format can not tell if the password is right. With a wrong one, there is only noise.
    pub fn with_password(head: &[u8], password: &[u8]) -> Result<Self> {
        let header = Header::read(head)?;
        let speakers = Speaker::usual(header.channels);
        let factors = if header.is_locked { password_factors(password) } else { [0; 8] };
        Ok(Decoder { header, speakers, factors })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.header.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Decodes a packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let (data, check) = packet.split_last_chunk().ok_or(DAMAGED)?;
        if crc32(data) != u32::from_le_bytes(*check) {
            return Err(DAMAGED);
        }
        let mut bits = BitReader::new(data);
        let shift = if self.header.bytes == 2 { 9 } else { 10 };
        let mut states = vec![Channel::new(self.factors, shift); self.speakers.len()];
        let slow_shift = if self.header.bytes == 1 { 4 } else { 5 };
        let mut channels = vec![Vec::new(); self.speakers.len()];
        let last_length = self.header.last_length() as usize;
        for i in 0..self.header.packet_length() as usize {
            // A packet does not say how many samples it has.
            if i == last_length && bits.remaining() < 8 {
                break;
            }
            for (state, channel) in states.iter_mut().zip(&mut channels) {
                let rest = state.read_rest(&mut bits)?;
                channel.push(state.add_prediction(rest, slow_shift));
            }
            join_channels(&mut channels, i);
        }
        let depth = 8 * self.header.bytes;
        Ok(Frame::from_whole(self.header.sample_rate, &self.speakers, &channels, depth))
    }
}

/// Undoes what makes channels that are like each other smaller.
#[inline]
fn join_channels(channels: &mut [Vec<i32>], i: usize) {
    if let [.., before, last] = channels {
        let mut above = last[i].wrapping_add(before[i] / 2);
        last[i] = above;
        for channel in channels.iter_mut().rev().skip(1) {
            above = above.wrapping_sub(channel[i]);
            channel[i] = above;
        }
    }
}

/// How the numbers of a channel are stored, for one of the two kinds of codes.
#[derive(Clone, Copy, Debug)]
struct Size {
    bits: u32,
    /// 16 times the mean.
    sum: u32,
}

impl Size {
    fn update(&mut self, value: u32) {
        self.sum = self.sum.wrapping_add(value).wrapping_sub(self.sum >> 4);
        let limit = |bits: u32| 1u32 << (bits + 4).min(31);
        if self.bits > 0 && self.sum < limit(self.bits) {
            self.bits -= 1;
        } else if self.bits < 31 && self.sum > limit(self.bits + 1) {
            self.bits += 1;
        }
    }
}

/// What a channel knows from the samples before.
#[derive(Clone, Debug)]
struct Channel {
    sizes: [Size; 2],
    /// The last samples, and how they changed.
    history: [i32; 8],
    /// How the factors change after the next sample.
    steps: [i32; 8],
    factors: [i32; 8],
    shift: u32,
    /// What the last prediction was wrong by.
    last_rest: i32,
    last: i32,
}

impl Channel {
    fn new(factors: [i32; 8], shift: u32) -> Self {
        let sizes = [Size { bits: 10, sum: 1 << 14 }; 2];
        let (history, steps) = ([0; 8], [0; 8]);
        Channel { sizes, history, steps, factors, shift, last_rest: 0, last: 0 }
    }

    /// Reads how far the prediction is off.
    #[inline]
    fn read_rest(&mut self, bits: &mut BitReader) -> Result<i32> {
        let value = match bits.ones()? {
            0 => bits.bits(self.sizes[0].bits)?,
            ones => {
                let size = self.sizes[1].bits;
                let value = ((ones - 1) << size).wrapping_add(bits.bits(size)?);
                self.sizes[1].update(value);
                value.wrapping_add(1 << self.sizes[0].bits)
            }
        };
        self.sizes[0].update(value);
        let half = (value >> 1) as i32;
        Ok(if value & 1 == 1 { half.wrapping_add(1) } else { -half })
    }

    /// Gives the next sample.
    #[inline]
    fn add_prediction(&mut self, rest: i32, slow_shift: u32) -> i32 {
        let sign = self.last_rest.signum();
        let mut sum = 1i32 << (self.shift - 1);
        for ((factor, step), value) in self.factors.iter_mut().zip(self.steps).zip(self.history) {
            *factor = factor.wrapping_add(sign * step);
            sum = sum.wrapping_add(factor.wrapping_mul(value));
        }
        self.last_rest = rest;
        let value = rest.wrapping_add(sum >> self.shift);

        self.steps.copy_within(1..5, 0);
        self.history.copy_within(1..5, 0);
        let [.., a, b, c, d] = self.history;
        for (step, (value, size)) in
            self.steps[4..].iter_mut().zip([(a, 1), (b, 2), (c, 2), (d, 4)])
        {
            *step = if value < 0 { -size } else { size };
        }
        let first = value.wrapping_sub(d);
        let second = first.wrapping_sub(c);
        self.history[4..].copy_from_slice(&[second.wrapping_sub(b), second, first, value]);

        let last = i64::from(self.last);
        self.last = value.wrapping_add((((last << slow_shift) - last) >> slow_shift) as i32);
        self.last
    }
}

/// The factors are the bytes of a checksum (CRC-64) of the password.
fn password_factors(password: &[u8]) -> [i32; 8] {
    let mut check = !0u64;
    for &byte in password {
        check ^= u64::from(byte) << 56;
        for _ in 0..8 {
            check = check << 1 ^ if check >> 63 == 1 { 0x42f0_e1eb_a9ea_3693 } else { 0 };
        }
    }
    (!check).to_le_bytes().map(|byte| i32::from(byte as i8))
}
