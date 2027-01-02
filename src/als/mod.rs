//! MPEG-4 ALS, a lossless format, mostly in `.mp4` files.
//!
//! [`AlsFile`] plays a whole file. For packets from another demuxer, there is [`Decoder`].
//!
//! Nothing is lost: the samples are the same as before they were compressed.
//!
//! ```no_run
//! let file = std::fs::read("calypso.mp4")?;
//! let als = audio_tracer::als::AlsFile::new(&file)?;
//! for frame in als.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod chances;
mod float;
mod tables;

use crate::bits::{BitReader, TOO_SHORT};
use crate::error::{DecodeError, Result};
use crate::frame::{from_whole, Frame, Speaker};
use crate::mp4;
use float::Floats;
use tables::{DISTANCE_FACTORS, FILTER_CODES, SHARES, TAILS};

const DAMAGED: DecodeError = DecodeError::Invalid("an ALS packet is damaged");
const NO_SETTINGS: DecodeError = DecodeError::Invalid("there are no settings for ALS");

/// More would only be in damaged files, and would need a lot of memory.
const MOST_CHANNELS: usize = 1024;

/// What the settings say.
#[derive(Clone, Debug)]
struct Settings {
    sample_rate: u32,
    /// The samples in each channel, if they are known.
    length: Option<u32>,
    channels: usize,
    /// The bits of a sample.
    depth: u32,
    is_float: bool,
    frame_length: usize,
    /// How many frames are between those that do not need the ones before. 0 means that there are none.
    restart: u32,
    /// Each of those frames starts with its size.
    has_sizes: bool,
    has_any_order: bool,
    filter_kind: usize,
    has_distance: bool,
    max_order: usize,
    /// The bits that say how a frame is split.
    split_bits: u32,
    has_chances: bool,
    has_parts: bool,
    has_pairs: bool,
    has_shares: bool,
    /// The bytes before the first frame.
    size: usize,
}

impl Settings {
    /// Reads them from the start of the format, or from what an MP4 file has before that.
    fn read(data: &[u8]) -> Result<Self> {
        let start =
            data.windows(4).take(16).position(|name| name == b"ALS\0").ok_or(NO_SETTINGS)?;
        let mut bits = BitReader::new(&data[start + 4..]);
        let sample_rate = bits.bits(32)?;
        let length = Some(bits.bits(32)?).filter(|&length| length != u32::MAX);
        let channels = bits.size(16)? + 1;
        if channels > MOST_CHANNELS {
            return Err(DecodeError::Unsupported("ALS with so many channels"));
        }
        bits.skip(3)?;
        let depth = match bits.bits(3)? {
            size @ 0..4 => 8 * (size + 1),
            _ => return Err(DecodeError::Unsupported("ALS samples of this size")),
        };
        let is_float = bits.flag()?;
        // The order of the bytes in the file before it was compressed
        bits.skip(1)?;
        let frame_length = bits.size(16)? + 1;
        let restart = bits.bits(8)?;
        let has_sizes = match bits.bits(2)? {
            0 | 2 => false,
            1 => true,
            _ => return Err(NO_SETTINGS),
        };
        let has_any_order = bits.flag()?;
        let filter_kind = bits.size(2)?;
        let has_distance = bits.flag()?;
        let max_order = bits.size(10)?;
        let split_bits = [0, 8, 16, 32][bits.size(2)?];
        let has_chances = bits.flag()?;
        let has_parts = bits.flag()?;
        let has_pairs = bits.flag()?;
        let has_shares = bits.flag()?;
        let (has_speakers, has_places, has_checksum) = (bits.flag()?, bits.flag()?, bits.flag()?);
        if bits.flag()? {
            return Err(DecodeError::Unsupported("ALS with the filters of RLS-LMS"));
        }
        // Where the auxiliary data starts is not needed
        bits.skip(6)?;
        if has_speakers {
            bits.skip(16)?;
        }
        if has_places {
            bits.skip(channels * size_of(channels) as usize)?;
            align(&mut bits)?;
        }
        // What the file had before and after the sound, before it was compressed
        let sizes =
            [bits.size(32)?, bits.size(32)?].map(|size| if size == 0xffff_ffff { 0 } else { size });
        let size = (start + 4 + bits.position() / 8)
            .saturating_add(sizes[0])
            .saturating_add(sizes[1])
            .saturating_add(if has_checksum { 4 } else { 0 });
        if sample_rate == 0 {
            return Err(DecodeError::Invalid("the settings of ALS are not possible"));
        }
        Ok(Settings {
            sample_rate,
            length,
            channels,
            depth,
            is_float,
            frame_length,
            restart,
            has_sizes,
            has_any_order,
            filter_kind,
            has_distance,
            max_order,
            split_bits,
            has_chances,
            has_parts,
            has_pairs,
            has_shares,
            size,
        })
    }

    /// The bits of the distance that the long filter goes back, which has more of them if there are
    /// more samples in the same time.
    fn distance_bits(&self) -> u32 {
        match self.sample_rate {
            ..96000 => 8,
            96000..192000 => 9,
            _ => 10,
        }
    }
}

/// A file in memory: an MP4 file, or one that starts with `ALS`.
#[derive(Clone, Debug)]
pub struct AlsFile<'a> {
    decoder: Decoder,
    packets: Vec<&'a [u8]>,
}

impl<'a> AlsFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if file.starts_with(b"ALS\0") {
            let decoder = Decoder::new(file)?;
            let start = decoder.settings.size;
            return Ok(AlsFile { decoder, packets: vec![file.get(start..).ok_or(NO_SETTINGS)?] });
        }
        let track = mp4::find_track(file, |settings| {
            settings.windows(4).take(16).any(|name| name == b"ALS\0")
        })?;
        Ok(AlsFile { decoder: Decoder::new(track.settings)?, packets: track.packets })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them. The format does not name them, so
    /// they are the usual ones for the number of channels.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// The number of samples in each channel, if the file says it.
    pub fn length(&self) -> Option<u64> {
        self.decoder.settings.length.map(u64::from)
    }

    /// Decodes all samples. After an error, it goes on with the next packet. Many files have only one.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let mut decoder = self.decoder.clone();
        let mut packets = self.packets.clone().into_iter();
        let mut rest: &[u8] = &[];
        std::iter::from_fn(move || {
            while rest.is_empty() {
                rest = packets.next()?;
            }
            if decoder.left() == 0 {
                return None;
            }
            Some(decoder.decode(&mut rest))
        })
    }
}

/// Decodes packets. Each one has one or more frames.
#[derive(Clone, Debug)]
pub struct Decoder {
    settings: Settings,
    speakers: Vec<Speaker>,
    /// The samples of each channel: first those that a filter can need, and then those of a frame.
    samples: Vec<Vec<i32>>,
    /// The number of the next frame.
    number: u32,
    floats: Option<Floats>,
}

impl Decoder {
    /// Makes a decoder. The settings are those that an MP4 file has for the decoder
    /// (`AudioSpecificConfig`).
    pub fn new(settings: &[u8]) -> Result<Self> {
        let settings = Settings::read(settings)?;
        Ok(Decoder {
            speakers: Speaker::sorted(&Speaker::usual(settings.channels)),
            samples: vec![Vec::new(); settings.channels],
            floats: settings.is_float.then(|| Floats::new(settings.channels)),
            settings,
            number: 0,
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.settings.sample_rate
    }

    /// The speakers in the order in which the frames have them. The format does not name them, so
    /// they are the usual ones for the number of channels.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Decodes the next frame of a packet, and moves `packet` to what comes after it. Most files
    /// have all frames in one packet.
    ///
    /// At the end of the sound, the frame has no samples. After an error, nothing is left of the
    /// packet.
    pub fn decode(&mut self, packet: &mut &[u8]) -> Result<Frame> {
        let data = std::mem::take(packet);
        if self.left() == 0 {
            return Ok(self.frame(vec![Vec::new(); self.settings.channels]));
        }
        let (channels, size) = self.decode_frame(data)?;
        *packet = &data[size..];
        Ok(self.frame(channels))
    }

    fn frame(&self, channels: Vec<Vec<f32>>) -> Frame {
        let speakers = Speaker::usual(self.settings.channels);
        Frame::new(self.settings.sample_rate, &speakers, channels)
    }

    /// The samples of the next frame.
    fn left(&self) -> usize {
        let all = self.settings.frame_length;
        let Some(length) = self.settings.length else { return all };
        let used = u64::from(self.number) * all as u64;
        u64::from(length).saturating_sub(used).min(all as u64) as usize
    }

    /// Decodes the channels of a frame, and gives its size.
    fn decode_frame(&mut self, packet: &[u8]) -> Result<(Vec<Vec<f32>>, usize)> {
        // Each channel has at least one byte
        if packet.len() < self.settings.channels {
            return Err(TOO_SHORT);
        }
        let length = self.left();
        let order = self.settings.max_order;
        for samples in &mut self.samples {
            // The last samples of the frame before go to the start
            let start = samples.len().saturating_sub(order);
            samples.drain(..start);
            let missing = order - samples.len();
            samples.splice(..0, std::iter::repeat_n(0, missing));
            samples.resize(order + length, 0);
        }
        let settings = &self.settings;
        let is_start = settings.restart != 0 && self.number.is_multiple_of(settings.restart);
        self.number = self.number.wrapping_add(1);
        let mut bits = BitReader::new(packet);
        if is_start && settings.has_sizes {
            bits.skip(32)?;
        }
        let no_shares = settings.has_shares && settings.has_pairs && bits.flag()?;
        align(&mut bits)?;
        if settings.has_shares && !no_shares {
            let (blocks, _) = read_split(&mut bits, settings, length)?;
            let mut start = order;
            for (i, &length) in blocks.iter().enumerate() {
                self.decode_shared(&mut bits, start, length, is_start && i == 0)?;
                start += length;
            }
        } else {
            let mut channels = &mut self.samples[..];
            while let [first, rest @ ..] = channels {
                let (blocks, mut is_alone) = read_split(&mut bits, settings, length)?;
                is_alone |= !settings.has_pairs || rest.is_empty();
                if is_alone {
                    decode_blocks(&mut bits, settings, &mut [first], &blocks, is_start)?;
                    channels = rest;
                    if settings.has_pairs && !channels.is_empty() {
                        // The other one of the pair
                        let (blocks, _) = read_split(&mut bits, settings, length)?;
                        decode_blocks(
                            &mut bits,
                            settings,
                            &mut [&mut channels[0]],
                            &blocks,
                            is_start,
                        )?;
                        channels = &mut channels[1..];
                    }
                } else {
                    decode_blocks(
                        &mut bits,
                        settings,
                        &mut [first, &mut rest[0]],
                        &blocks,
                        is_start,
                    )?;
                    channels = &mut rest[1..];
                }
            }
        }
        align(&mut bits)?;
        let samples: Vec<_> = self.samples.iter().map(|samples| &samples[order..]).collect();
        let channels = match &mut self.floats {
            Some(floats) => floats.read(&mut bits, &samples, is_start)?,
            None => {
                let depth = self.settings.depth;
                samples.iter().map(|samples| from_whole(samples, depth)).collect()
            }
        };
        align(&mut bits)?;
        Ok((channels, bits.position() / 8))
    }

    /// Decodes a block of all channels, where each one can have parts of others.
    fn decode_shared(
        &mut self,
        bits: &mut BitReader,
        start: usize,
        length: usize,
        is_start: bool,
    ) -> Result<()> {
        let count = self.settings.channels;
        let mut blocks = Vec::with_capacity(count);
        let mut shares = Vec::with_capacity(count);
        for (i, samples) in self.samples.iter_mut().enumerate() {
            blocks.push(Block::read(
                bits,
                &self.settings,
                &mut samples[start..][..length],
                is_start,
                false,
            )?);
            shares.push(read_shares(bits, &self.settings, i)?);
        }
        // A channel needs the others that belong to it to be complete first.
        let mut is_done = vec![false; count];
        for first in 0..count {
            let mut open = vec![(first, 0)];
            while let Some((channel, next)) = open.pop() {
                if next == 0 && std::mem::replace(&mut is_done[channel], true) {
                    continue;
                }
                if let Some(share) = shares[channel].get(next) {
                    open.push((channel, next + 1));
                    open.push((share.from, 0));
                    continue;
                }
                if blocks[channel].is_same {
                    continue;
                }
                let mut samples = std::mem::take(&mut self.samples[channel]);
                for share in &shares[channel] {
                    if share.from != channel {
                        let from = &self.samples[share.from][start..][..length];
                        share.add(&mut samples[start..][..length], from);
                    }
                }
                self.samples[channel] = samples;
            }
        }
        for (samples, block) in self.samples.iter_mut().zip(&blocks) {
            block.finish(&mut samples[..start + length], start, is_start);
        }
        Ok(())
    }
}

fn align(bits: &mut BitReader) -> Result<()> {
    bits.skip(bits.position().wrapping_neg() % 8)
}

/// Reads the lengths of the blocks of a frame, and whether a channel is not part of a pair.
fn read_split(
    bits: &mut BitReader,
    settings: &Settings,
    length: usize,
) -> Result<(Vec<usize>, bool)> {
    let split = match settings.split_bits {
        0 => 0,
        count => bits.bits(count)? << (32 - count),
    };
    // Each bit splits a part in two. They come by level, from the whole frame to the smallest parts.
    let mut blocks = Vec::new();
    let mut open = vec![(1, 0)];
    while let Some((place, level)) = open.pop() {
        if place < 32 && split >> (31 - place) & 1 == 1 {
            open.extend([(2 * place + 1, level + 1), (2 * place, level + 1)]);
        } else {
            blocks.push(settings.frame_length >> level);
        }
    }
    // The last frame can be shorter
    let mut left = length;
    for block in &mut blocks {
        *block = left.min(*block);
        left -= *block;
    }
    blocks.retain(|&block| block != 0);
    Ok((blocks, split >> 31 == 1))
}

/// Decodes the blocks of one or two channels. Two can have their difference in place of one.
fn decode_blocks(
    bits: &mut BitReader,
    settings: &Settings,
    channels: &mut [&mut Vec<i32>],
    blocks: &[usize],
    is_start: bool,
) -> Result<()> {
    let order = settings.max_order;
    let mut start = order;
    for (i, &length) in blocks.iter().enumerate() {
        let is_start = is_start && i == 0;
        let end = start + length;
        if let [channel] = channels {
            let block = Block::read(bits, settings, &mut channel[start..end], is_start, true)?;
            block.finish(&mut channel[..end], start, is_start);
        } else if let [a, b] = channels {
            let first = Block::read(bits, settings, &mut a[start..end], is_start, true)?;
            let second = Block::read(bits, settings, &mut b[start..end], is_start, true)?;
            // The filter also needs the differences before this block
            let history = start - order..start;
            let kept = (a[history.clone()].to_vec(), b[history.clone()].to_vec());
            let change = |(a, b): (&i32, &i32)| b.wrapping_sub(*a);
            let differences: Vec<_> = kept.0.iter().zip(&kept.1).map(change).collect();
            for (channel, block, kept) in
                [(&mut **a, &first, &kept.0), (&mut **b, &second, &kept.1)]
            {
                if block.is_difference {
                    channel[history.clone()].copy_from_slice(&differences);
                }
                block.finish(&mut channel[..end], start, is_start);
                channel[history.clone()].copy_from_slice(kept);
            }
            for (a, b) in a[start..end].iter_mut().zip(&mut b[start..end]) {
                if first.is_difference {
                    *a = b.wrapping_sub(*a);
                } else if second.is_difference {
                    *b = b.wrapping_add(*a);
                }
            }
        }
        start = end;
    }
    Ok(())
}

/// What a block has apart from its numbers.
struct Block {
    is_difference: bool,
    /// How many of the lowest bits are always 0.
    shift: u32,
    long: Option<LongFilter>,
    /// The numbers of the filter, with 20 bits after the point.
    filter: Vec<i32>,
    /// All samples are the same, so there is no filter.
    is_same: bool,
}

/// A signed number with a Rice code.
fn rice(bits: &mut BitReader, size: u32) -> Result<i32> {
    let mut count = 0u32;
    loop {
        let ahead = (bits.ahead() >> 32) as u32;
        let ones = ahead.leading_ones();
        if ones < 32 {
            bits.skip(ones as usize + 1)?;
            count = count.checked_add(ones).ok_or(DAMAGED)?;
            break;
        }
        bits.skip(32)?;
        count += 32;
    }
    if size == 0 {
        // Odd ones are negative
        return Ok((count >> 1) as i32 ^ -((count & 1) as i32));
    }
    let is_positive = bits.flag()?;
    let number = ((count << (size - 1)) | bits.bits(size - 1)?) as i32;
    Ok(if is_positive { number } else { !number })
}

/// The bits that are needed for the numbers below this one.
fn size_of(count: usize) -> u32 {
    count.next_power_of_two().ilog2()
}

impl Block {
    /// Reads a block. The samples are only what the filter did not guess.
    fn read(
        bits: &mut BitReader,
        settings: &Settings,
        samples: &mut [i32],
        is_start: bool,
        is_aligned: bool,
    ) -> Result<Block> {
        let length = samples.len();
        if !bits.flag()? {
            let is_silent = !bits.flag()?;
            let is_difference = bits.flag()?;
            bits.skip(5)?;
            let depth = if settings.is_float { 24 } else { settings.depth };
            samples.fill(if is_silent { 0 } else { bits.signed(depth)? });
            return Ok(Block {
                is_difference,
                shift: 0,
                long: None,
                filter: Vec::new(),
                is_same: true,
            });
        }
        let is_difference = bits.flag()?;
        let parts = match (settings.has_chances, settings.has_parts) {
            (true, true) => 1 << bits.bits(2)?,
            (false, false) => 1,
            _ => 1 << (2 * bits.bits(1)?),
        };
        if !length.is_multiple_of(parts) {
            return Err(DAMAGED);
        }
        // The parameter of the Rice code. With chances, the lower four bits are their kind.
        let extra = if settings.depth > 16 { 1 } else { 0 };
        let first = bits.bits(extra + if settings.has_chances { 8 } else { 4 })? as i32;
        let mut sizes = vec![first];
        for i in 1..parts {
            let change = rice(bits, if settings.has_chances { 2 } else { 0 })?;
            sizes.push(sizes[i - 1].checked_add(change).ok_or(DAMAGED)?);
        }
        let limit = if settings.depth > 16 { 31 } else { 15 };
        let highest = if settings.has_chances { 16 * limit + 15 } else { limit };
        if sizes.iter().any(|size| !(0..=highest).contains(size)) {
            return Err(DAMAGED);
        }
        let shift = if bits.flag()? { bits.bits(4)? + 1 } else { 0 };

        let order = if settings.has_any_order {
            let most = (length >> 3).saturating_sub(1).clamp(2, settings.max_order.max(1) + 1);
            bits.size(size_of(most))?
        } else {
            settings.max_order
        };
        if order > settings.max_order {
            return Err(DAMAGED);
        }
        let filter = read_filter(bits, settings.filter_kind, order)?;

        let long = match settings.has_distance && bits.flag()? {
            true => Some(LongFilter::read(bits, settings, order)?),
            false => None,
        };

        let mut start = 0;
        let size = |i: usize| {
            let size = sizes[i] as u32;
            if settings.has_chances {
                size >> 4
            } else {
                size
            }
        };
        if is_start {
            // The filter can not guess much there
            start = order.min(3).min(length);
            let sizes = [
                settings.depth - 4,
                (size(0) + 3).min(limit as u32),
                (size(0) + 1).min(limit as u32),
            ];
            for (sample, size) in samples[..start].iter_mut().zip(sizes) {
                *sample = rice(bits, size)?;
            }
        }
        let part = length / parts;
        if settings.has_chances {
            let less = (size_of(length).saturating_sub(3) / 2).min(5);
            let kinds: Vec<_> = (0..parts)
                .map(|i| {
                    let low = size(i).saturating_sub(less);
                    (sizes[i] as usize & 15, low, 5 + low - size(i))
                })
                .collect();
            let range = |i: usize| (i * part).max(start)..((i + 1) * part).max(start);
            let mut symbols = chances::Decoder::new(bits);
            for (i, &(kind, _, step)) in kinds.iter().enumerate() {
                samples[range(i)].fill_with(|| symbols.next(kind, step).into());
            }
            symbols.finish(bits)?;
            for (i, &(kind, low, step)) in kinds.iter().enumerate() {
                let tail = i32::from(TAILS[kind][step as usize]);
                let largest =
                    [2, 3, 4][usize::from(kind > 2) + usize::from(kind > 10)] << (5 - step);
                for sample in &mut samples[range(i)] {
                    let symbol = *sample;
                    *sample = if symbol == tail {
                        let more = rice(bits, size(i))?;
                        if more >= 0 {
                            more.wrapping_add(largest << low)
                        } else {
                            more.wrapping_sub((largest - 1) << low)
                        }
                    } else {
                        let symbol = symbol - i32::from(symbol > tail);
                        let upper = if symbol & 1 == 1 { -(symbol >> 1) - 1 } else { symbol >> 1 };
                        upper << low | bits.bits(low)? as i32
                    };
                }
            }
        } else {
            for (i, sample) in samples.iter_mut().enumerate().skip(start) {
                *sample = rice(bits, size(i / part))?;
            }
        }
        if is_aligned {
            align(bits)?;
        }
        Ok(Block { is_difference, shift, long, filter, is_same: false })
    }

    /// Adds what the filter guesses to the samples from `start` on.
    fn finish(&self, samples: &mut [i32], start: usize, is_start: bool) {
        if self.is_same {
            return;
        }
        if let Some(long) = &self.long {
            long.add(&mut samples[start..]);
        }
        let order = self.filter.len();
        let mut kept = Vec::new();
        if self.shift != 0 && !is_start {
            kept = samples[start - order..start].to_vec();
            samples[start - order..start].iter_mut().for_each(|sample| *sample >>= self.shift);
        }
        let mut factors = Vec::with_capacity(order);
        if !is_start {
            self.filter.iter().for_each(|&number| add_factor(&mut factors, number));
        }
        for i in start..samples.len() {
            let used = factors.len();
            let (before, rest) = samples.split_at_mut(i);
            let pairs = factors.iter().zip(before[i - used..].iter().rev());
            let sum = pairs.fold(1i64 << 19, |sum, (&factor, &sample)| {
                sum.wrapping_add(i64::from(factor) * i64::from(sample))
            });
            rest[0] = rest[0].wrapping_sub((sum >> 20) as i32);
            // At the start, the filter grows with the samples there are
            if used < order {
                add_factor(&mut factors, self.filter[used]);
            }
        }
        if !kept.is_empty() {
            samples[start - order..start].copy_from_slice(&kept);
        }
        if self.shift != 0 {
            samples[start..].iter_mut().for_each(|sample| *sample <<= self.shift);
        }
    }
}

/// Makes the filter longer by one.
fn add_factor(factors: &mut Vec<i32>, number: i32) {
    let count = factors.len();
    let part = |factor: i32| ((i64::from(number) * i64::from(factor) + (1 << 19)) >> 20) as i32;
    for i in 0..count.div_ceil(2) {
        let (a, b) = (factors[i], factors[count - 1 - i]);
        factors[i] = a.wrapping_add(part(b));
        if i != count - 1 - i {
            factors[count - 1 - i] = b.wrapping_add(part(a));
        }
    }
    factors.push(number);
}

fn read_filter(bits: &mut BitReader, kind: usize, order: usize) -> Result<Vec<i32>> {
    let mut filter = Vec::with_capacity(order);
    for i in 0..order {
        let number = if kind == 3 {
            bits.bits(7)? as i32 - 64
        } else {
            let (add, size) = match i {
                0..127 => FILTER_CODES[kind].get(i).copied().unwrap_or((i as i32 & 1, 2)),
                _ => (0, 1),
            };
            rice(bits, size)?.wrapping_add(add)
        };
        if !(-64..64).contains(&number) {
            return Err(DAMAGED);
        }
        // The first two have smaller steps near -1 and 1
        let place = number + 64;
        let fine = 128 * place * (place + 1) - 1_048_544;
        filter.push(match i {
            0 => fine,
            1 => -fine,
            _ => (number << 14) + (1 << 13),
        });
    }
    Ok(filter)
}

/// A filter for sounds that repeat after some time.
struct LongFilter {
    distance: usize,
    factors: [i32; 5],
}

impl LongFilter {
    fn read(bits: &mut BitReader, settings: &Settings, order: usize) -> Result<Self> {
        let first = [rice(bits, 1)?, rice(bits, 2)?];
        let ones = (bits.ahead() >> 60) as u32;
        let row = (ones << 28).leading_ones().min(4) as usize;
        bits.skip(row + 1)?;
        let middle = DISTANCE_FACTORS.get(row).ok_or(DAMAGED)?[bits.size(2)?];
        let last = [rice(bits, 2)?, rice(bits, 1)?];
        let [a, b, d, e] =
            [first[0], first[1], last[0], last[1]].map(|factor| factor.wrapping_mul(8));
        let distance = bits.size(settings.distance_bits())? + (order + 1).max(4);
        Ok(LongFilter { distance, factors: [a, b, middle, d, e] })
    }

    fn add(&self, samples: &mut [i32]) {
        for i in self.distance.saturating_sub(2)..samples.len() {
            let mut sum = 64i64;
            for (k, &factor) in self.factors.iter().enumerate() {
                // From two samples after the distance to two before it
                let place = (i + k).checked_sub(self.distance + 2);
                if let Some(place) = place {
                    sum += i64::from(factor) * i64::from(samples[place]);
                }
            }
            samples[i] = samples[i].wrapping_add((sum >> 7) as i32);
        }
    }
}

/// How much of another channel belongs to this one.
struct Share {
    from: usize,
    factors: [i32; 3],
    /// The same for samples at another time, and how much later they are.
    others: Option<([i32; 3], isize)>,
}

fn read_shares(bits: &mut BitReader, settings: &Settings, channel: usize) -> Result<Vec<Share>> {
    let mut shares = Vec::new();
    while !bits.flag()? {
        if shares.len() >= settings.channels {
            return Err(DAMAGED);
        }
        let from = bits.size(size_of(settings.channels))?;
        if from >= settings.channels {
            return Err(DAMAGED);
        }
        if from == channel {
            shares.push(Share { from, factors: [0; 3], others: None });
            continue;
        }
        let has_others = bits.flag()?;
        let factor = |bits: &mut BitReader, size, add| -> Result<i32> {
            Ok(SHARES[rice(bits, size)?.saturating_add(add).clamp(0, 31) as usize])
        };
        let factors = [factor(bits, 1, 16)?, factor(bits, 2, 14)?, factor(bits, 1, 16)?];
        let mut others = None;
        if has_others {
            let factors = [factor(bits, 1, 16)?, factor(bits, 1, 16)?, factor(bits, 1, 16)?];
            let is_before = bits.flag()?;
            let time = bits.size(settings.distance_bits() - 3)? as isize + 3;
            others = Some((factors, if is_before { -time } else { time }));
        }
        shares.push(Share { from, factors, others });
    }
    align(bits)?;
    Ok(shares)
}

impl Share {
    fn add(&self, samples: &mut [i32], from: &[i32]) {
        let time = self.others.map_or(0, |(_, time)| time);
        let first = 1 + (-time).max(0) as usize;
        let last = samples.len().saturating_sub(1 + time.max(0) as usize);
        for (i, sample) in samples.iter_mut().enumerate().take(last).skip(first) {
            let sum = |factors: [i32; 3], middle: usize| -> i64 {
                let pairs = factors.iter().zip(&from[middle - 1..=middle + 1]);
                pairs.map(|(&factor, &sample)| i64::from(factor) * i64::from(sample)).sum()
            };
            let mut all = 64 + sum(self.factors, i);
            if let Some((factors, time)) = self.others {
                all += sum(factors, i.wrapping_add_signed(time));
            }
            *sample = sample.wrapping_add((all >> 7) as i32);
        }
    }
}
