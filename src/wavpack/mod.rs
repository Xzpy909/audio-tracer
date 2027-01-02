//! WavPack, with all that version 4 and 5 can store: also files with a loss, floating point samples
//! and DSD.
//!
//! [`WavPackReader`] finds the packets of a `.wv` file.
//!
//! ```no_run
//! use audio_tracer::wavpack::{Decoder, WavPackReader};
//!
//! let file = std::fs::read("moonforge.wv")?;
//! let mut decoder = Decoder::new();
//! for packet in WavPackReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Files with a loss can have a second file, which ends with `.wvc`. Together, nothing is lost. The
//! reader gives the packets of both, and [`Decoder::decode_with_correction`] takes them.
//!
//! Files from before version 4 are different and have no packets. [`OldWavPackFile`] reads them.
//!
//! Matroska leaves out a part of each block. The demuxer has to put it back.

mod block;
mod codes;
mod dsd;
mod filter;
mod finish;
mod old;
mod shape;

use crate::dsd::filter::DsdFilter;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use block::{Block, Header, LowBits};

pub use old::OldWavPackFile;

const DAMAGED: DecodeError = DecodeError::Invalid("a WavPack block is damaged");

/// The samples of each channel.
type Channels = Vec<Vec<i32>>;

/// Decodes the packets of a stream.
///
/// Only DSD needs the packet before. It is turned into normal samples, one for 8 bits. For the most
/// common kind, that gives a sample rate of 352.8 kHz.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    dsd: Vec<DsdFilter>,
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.dsd.clear();
    }

    /// Decodes a packet. It mostly gives half a second or a second of sound.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        self.decode_blocks(packet, None)
    }

    /// Decodes a packet together with the one from the correction file. The result has no loss.
    pub fn decode_with_correction(&mut self, packet: &[u8], correction: &[u8]) -> Result<Frame> {
        self.decode_blocks(packet, Some(correction))
    }

    fn decode_blocks(&mut self, packet: &[u8], correction: Option<&[u8]>) -> Result<Frame> {
        let mut corrections = correction.map(blocks);
        let mut first: Option<Block> = None;
        let mut channels = Vec::new();
        let mut speed = 1;
        for data in blocks(packet) {
            let mut block = Block::read(data?)?;
            if let Some(corrections) = &mut corrections {
                let missing = DecodeError::Invalid("a WavPack correction is missing");
                block.correct(corrections.next().ok_or(missing)??)?;
            }
            let sound = if block.header.flags.is_dsd() {
                let (new_speed, sound) = self.decode_dsd(&block, channels.len())?;
                speed = new_speed;
                sound
            } else {
                decode_samples(&block)?
            };
            channels.extend(sound);
            let first = first.get_or_insert(block);
            if channels.last().is_some_and(|channel| channel.len() != first.header.samples as usize)
            {
                return Err(DAMAGED);
            }
        }
        let first = first.ok_or(DecodeError::Invalid("a WavPack packet has no sound"))?;
        let (count, mask) = first.channels.unwrap_or((channels.len(), 0));
        if count != channels.len() {
            return Err(DecodeError::Invalid("a WavPack packet does not have all channels"));
        }
        let rate = first.sample_rate.and_then(|rate| rate.checked_mul(speed)).filter(|&r| r > 0);
        let rate = rate.ok_or(DecodeError::Invalid("a WavPack file has no sample rate"))?;
        Ok(Frame::new(rate, &Speaker::named(mask, count), channels))
    }

    /// Decodes a block with DSD. The channels start with the number `start`. The first result is how
    /// many times higher the sample rate is than the block says.
    fn decode_dsd(&mut self, block: &Block, start: usize) -> Result<(u32, Vec<Vec<f32>>)> {
        let header = &block.header;
        let count = if header.flags.has_one_channel() { 1 } else { 2 };
        let data = block.dsd.ok_or(DAMAGED)?;
        let (speed, bytes) = dsd::unpack(data, count, header.samples as usize)?;
        let mut sum = !0u32;
        for i in 0..header.samples as usize {
            for channel in &bytes {
                sum = sum.wrapping_mul(3).wrapping_add(channel[i].into());
            }
        }
        if sum != header.check {
            return Err(DAMAGED);
        }
        if self.dsd.len() < start + count {
            self.dsd.resize(start + count, DsdFilter::new());
        }
        let filters = &mut self.dsd[start..];
        let channels = bytes
            .iter()
            .zip(filters)
            .map(|(bytes, filter)| bytes.iter().map(|&byte| filter.add(byte)).collect::<Vec<_>>());
        Ok((speed, copy_mono(channels.collect(), block)))
    }
}

/// If both speakers of a block have the same sound, it is only stored once.
fn copy_mono(mut channels: Vec<Vec<f32>>, block: &Block) -> Vec<Vec<f32>> {
    if channels.len() == 1 && !block.header.flags.is_mono() {
        channels.push(channels[0].clone());
    }
    channels
}

/// Decodes a block with normal samples.
fn decode_samples(block: &Block) -> Result<Vec<Vec<f32>>> {
    let flags = block.header.flags;
    let mut codes = block.codes.clone();
    let correction = block.correction.filter(|_| flags.is_hybrid());
    let main = block.main.ok_or(DAMAGED)?;
    let samples = block.header.samples as usize;
    let (mut channels, corrections) = codes.read(flags, samples, main, correction)?;
    let is_crossed = flags.is_crossed() && channels.len() == 2;

    let add = |channels: &[Vec<i32>], corrections: Vec<Vec<i32>>| {
        let mut exact = corrections;
        for (exact, channel) in exact.iter_mut().flatten().zip(channels.iter().flatten()) {
            *exact = exact.wrapping_add(*channel);
        }
        exact
    };
    let mut passes = block.passes.clone();
    if let Some(corrections) = corrections {
        let mut exact;
        if is_crossed {
            exact = add(&channels, corrections);
            for pass in passes.iter_mut().rev() {
                pass.apply(&mut channels, Some(&mut exact));
            }
        } else {
            for pass in passes.iter_mut().rev() {
                pass.apply(&mut channels, None);
            }
            exact = add(&channels, corrections);
        }
        if flags.is_joint() {
            split_joint(&mut exact);
        }
        if flags.is_shaped() {
            if flags.is_joint() {
                split_joint(&mut channels);
            }
            let mut shaper = block.shaper.clone();
            for (i, (channel, exact)) in channels.iter().zip(&mut exact).enumerate() {
                shaper.undo(flags, i, channel, exact);
            }
        }
        channels = exact;
    } else {
        for pass in passes.iter_mut().rev() {
            pass.apply(&mut channels, None);
        }
        if flags.is_joint() {
            split_joint(&mut channels);
        }
    }

    let sum = match &channels[..] {
        [one] => one.iter().fold(!0u32, |sum, &s| sum.wrapping_mul(3).wrapping_add(s as u32)),
        [first, second, ..] => first.iter().zip(second).fold(!0u32, |sum, (&a, &b)| {
            sum.wrapping_mul(9).wrapping_add((a as u32).wrapping_mul(3)).wrapping_add(b as u32)
        }),
        [] => 0,
    };
    if sum != block.header.check {
        return Err(DAMAGED);
    }

    let has_loss = flags.is_hybrid() && block.correction.is_none();
    let sound = if flags.is_float() {
        finish_float(block, channels)?
    } else {
        finish_whole(block, &mut channels, has_loss)?;
        let scale = 1.0 / (1u32 << (8 * flags.bytes() - 1)) as f32;
        let convert = |channel: Vec<i32>| channel.iter().map(|&s| s as f32 * scale).collect();
        channels.into_iter().map(convert).collect()
    };
    Ok(copy_mono(sound, block))
}

/// Makes the two channels from their difference and their mean.
fn split_joint(channels: &mut [Vec<i32>]) {
    if let [first, second] = channels {
        for (a, b) in first.iter_mut().zip(second) {
            *b = b.wrapping_sub(*a >> 1);
            *a = a.wrapping_add(*b);
        }
    }
}

fn finish_float(block: &Block, mut channels: Vec<Vec<i32>>) -> Result<Vec<Vec<f32>>> {
    if let Some(extra) = block.extra {
        finish::add_extra(block.float, &mut channels, extra, block.extra_is_new)?;
    } else {
        for sample in channels.iter_mut().flatten() {
            *sample = block.float.finish_without_extra(*sample) as i32;
        }
    }
    let scale = 2f32.powi(127 - block.float.loudest);
    let convert = |&bits: &i32| {
        let sample = f32::from_bits(bits as u32) * scale;
        if sample.is_finite() {
            sample
        } else {
            0.0
        }
    };
    Ok(channels.iter().map(|channel| channel.iter().map(convert).collect()).collect())
}

fn finish_whole(block: &Block, channels: &mut [Vec<i32>], has_loss: bool) -> Result<()> {
    let flags = block.header.flags;
    let mut shift = flags.shift();
    if flags.has_low_bits() {
        let low_bits = block.low_bits;
        if let Some(extra) = block.extra {
            finish::add_extra(low_bits, channels, extra, block.extra_is_new)?;
        } else if low_bits.stored > 0 {
            shift += low_bits.count();
        } else {
            let LowBits { mut zeros, mut ones, mut copies, .. } = low_bits;
            // The limit below needs to know about some of the bits.
            while has_loss && flags.bytes() == 4 && shift < 8 {
                let count = [&mut zeros, &mut ones, &mut copies].into_iter().find(|c| **c > 0);
                let Some(count) = count else { break };
                *count -= 1;
                shift += 1;
            }
            let low_bits = LowBits { zeros, ones, copies, ..low_bits };
            channels.iter_mut().flatten().for_each(|sample| *sample = low_bits.add_same(*sample));
        }
    }
    shift &= 31;
    // Something that is a bit off can be too loud.
    let most = if has_loss { i32::MAX >> (32 - 8 * flags.bytes()) >> shift } else { i32::MAX };
    for sample in channels.iter_mut().flatten() {
        *sample = (*sample).clamp(!most, most) << shift;
    }
    Ok(())
}

/// Gives the blocks of a packet that have sound.
fn blocks(mut packet: &[u8]) -> impl Iterator<Item = Result<&[u8]>> {
    std::iter::from_fn(move || {
        while !packet.is_empty() {
            let header = match Header::read(packet) {
                Ok(header) if header.size <= packet.len() => header,
                result => {
                    packet = &[];
                    return Some(Err(result.err().unwrap_or(DAMAGED)));
                }
            };
            let block;
            (block, packet) = packet.split_at(header.size);
            if header.samples > 0 {
                return Some(Ok(block));
            }
        }
        None
    })
}

/// Gives the packets of a `.wv` or `.wvc` file in memory. A packet has the blocks for all channels.
///
/// Damaged parts give an error, and then it goes on with the next packet. Tags are left out.
#[derive(Clone, Debug)]
pub struct WavPackReader<'a> {
    file: &'a [u8],
}

impl<'a> WavPackReader<'a> {
    /// Reads a file from its start.
    pub fn new(file: &'a [u8]) -> Self {
        WavPackReader { file }
    }

    /// Goes to the next place where a packet can start.
    fn skip_to_start(&mut self) {
        let is_start = |data: &[u8]| {
            let is_good = |header: Header| {
                header.samples > 0 && header.flags.is_first() && header.size <= data.len()
            };
            data.starts_with(b"wvpk") && Header::read(data).is_ok_and(is_good)
        };
        let start = (1..self.file.len()).find(|&i| is_start(&self.file[i..]));
        self.file = start.map_or(&[], |start| &self.file[start..]);
    }
}

/// The size of the packet at the start of `data`.
fn packet_size(data: &[u8]) -> Result<usize> {
    let mut size = 0;
    let mut has_sound = false;
    loop {
        let header = Header::read(&data[size..])?;
        size += header.size;
        if size > data.len() {
            return Err(DecodeError::Invalid("a WavPack block is cut off"));
        }
        if header.samples > 0 {
            if header.flags.is_first() == has_sound {
                return Err(DecodeError::Invalid("a WavPack packet does not have all channels"));
            }
            if header.flags.is_last() {
                return Ok(size);
            }
            has_sound = true;
        }
    }
}

impl<'a> Iterator for WavPackReader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // The last blocks can be only for checksums and the like.
        while let Ok(header) = Header::read(self.file) {
            match self.file.get(header.size..) {
                Some(rest) if header.samples == 0 => self.file = rest,
                _ => break,
            }
        }
        if [&b"APETAGEX"[..], b"TAG", b"ID3"].iter().any(|tag| self.file.starts_with(tag)) {
            self.skip_to_start();
        }
        if self.file.is_empty() {
            return None;
        }
        match packet_size(self.file) {
            Ok(size) => {
                let packet;
                (packet, self.file) = self.file.split_at(size);
                Some(Ok(packet))
            }
            Err(error) => {
                self.skip_to_start();
                Some(Err(error))
            }
        }
    }
}
