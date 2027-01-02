//! Shorten, an old lossless format that many recordings of concerts are in (`.shn`).
//!
//! ```no_run
//! let file = std::fs::read("calypso.shn")?;
//! let shorten = audio_tracer::shorten::ShortenFile::new(&file)?;
//! for frame in shorten.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::{aiff, wav};

const DAMAGED: DecodeError = DecodeError::Invalid("a Shorten file is damaged");

/// What comes next in a file.
mod command {
    pub const QUIT: u32 = 4;
    pub const BLOCK_SIZE: u32 = 5;
    pub const SHIFT: u32 = 6;
    pub const PREDICTION: u32 = 7;
    pub const SILENCE: u32 = 8;
    pub const BYTES: u32 = 9;
}

/// A number with any size: the zeros before the first 1 are its upper part.
fn number(bits: &mut BitReader, size: u32) -> Result<u32> {
    let mut upper = 0u32;
    while !bits.flag()? {
        upper += 1;
    }
    let lower = bits.bits(size)?;
    if u64::from(upper) << size > 0x7fff_ffff {
        return Err(DAMAGED);
    }
    Ok(upper << size | lower)
}

/// A number that can be negative.
fn signed(bits: &mut BitReader, size: u32) -> Result<i32> {
    let value = number(bits, size + 1)?;
    Ok((value >> 1) as i32 ^ -((value & 1) as i32))
}

/// A number that comes after its size.
fn sized(bits: &mut BitReader) -> Result<usize> {
    let size = number(bits, 2)?;
    if size > 31 {
        return Err(DAMAGED);
    }
    Ok(number(bits, size)? as usize)
}

/// A `.shn` file in memory.
#[derive(Clone, Debug)]
pub struct ShortenFile<'a> {
    sample_rate: u32,
    speakers: Vec<Speaker>,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    state: State<'a>,
}

impl<'a> ShortenFile<'a> {
    /// Reads the start of a file.
    ///
    /// The sample rate is in the header of the WAV or AIFF file that it was made from. Without one, it is
    /// 44100.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let (version, data) = match file {
            [b'a', b'j', b'k', b'g', version, data @ ..] => (*version, data),
            _ => return Err(DecodeError::Invalid("this is not Shorten")),
        };
        if !(1..=3).contains(&version) {
            return Err(DecodeError::Unsupported("this version of Shorten"));
        }
        let mut bits = BitReader::new(data);
        let (depth, middle) = match sized(&mut bits)? {
            1 => (8, 0),
            2 => (8, 0x80),
            3 | 5 => (16, 0),
            4 | 6 => (16, 0x8000),
            _ => return Err(DecodeError::Unsupported("this kind of samples in a Shorten file")),
        };
        let count = sized(&mut bits)?;
        let [block_size, order, means] = [sized(&mut bits)?, sized(&mut bits)?, sized(&mut bits)?];
        for _ in 0..sized(&mut bits)? {
            number(&mut bits, 7)?;
        }
        if !(1..=64).contains(&count) || block_size > MAX_BLOCK || order > 1024 || means > 1024 {
            return Err(DAMAGED);
        }

        // The header of the other file is before all sound.
        let mut head = Vec::new();
        loop {
            let mut ahead = bits.clone();
            if number(&mut ahead, 2)? != command::BYTES {
                break;
            }
            let size = number(&mut ahead, 5)?;
            for _ in 0..size {
                head.push(number(&mut ahead, 8)? as u8);
            }
            bits = ahead;
        }
        let (sample_rate, stored) = read_head(&head)
            .filter(|(_, speakers)| speakers.len() == count)
            .unwrap_or_else(|| (44100, Speaker::usual(count)));

        let channel = Channel {
            last: vec![0; order.max(3)],
            means: vec![middle; means.max(1)],
            samples: Vec::new(),
        };
        let state = State {
            bits,
            is_old: version == 1,
            depth,
            middle,
            has_means: means > 0,
            block_size,
            shift: 0,
            channels: vec![channel; count],
        };
        let speakers = Speaker::sorted(&stored);
        Ok(ShortenFile { sample_rate, speakers, stored, state })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Decodes all blocks. There are no packets in this format, so nothing comes after an error.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let (sample_rate, speakers) = (self.sample_rate, self.stored.clone());
        let mut state = Some(self.state.clone());
        std::iter::from_fn(move || {
            let now = state.as_mut()?;
            let result = now.next_block().transpose();
            let frame = result.map(|result| {
                result
                    .map(|channels| Frame::from_whole(sample_rate, &speakers, &channels, now.depth))
            });
            if !matches!(frame, Some(Ok(_))) {
                state = None;
            }
            frame
        })
    }
}

/// The sample rate and the speakers of a WAV or AIFF file.
fn read_head(head: &[u8]) -> Option<(u32, Vec<Speaker>)> {
    if let Ok(file) = wav::WavFile::new(head) {
        return Some((file.sample_rate(), file.stored_speakers().to_vec()));
    }
    let file = aiff::AiffFile::new(head).ok()?;
    Some((file.sample_rate(), file.stored_speakers().to_vec()))
}

const MAX_BLOCK: usize = 1 << 16;
/// Factors of a prediction are stored as multiples of 1/32.
const FACTOR_SIZE: u32 = 5;

#[derive(Clone, Debug)]
struct State<'a> {
    bits: BitReader<'a>,
    /// Version 1 rounds in another way.
    is_old: bool,
    depth: u32,
    /// What silence is stored as.
    middle: i32,
    has_means: bool,
    block_size: usize,
    /// How many of the lowest bits are always 0, and not stored.
    shift: u32,
    channels: Vec<Channel>,
}

#[derive(Clone, Debug)]
struct Channel {
    /// The last samples, from the oldest to the newest.
    last: Vec<i32>,
    /// The mean of each of the last blocks.
    means: Vec<i32>,
    samples: Vec<i32>,
}

impl State<'_> {
    /// The next block of all channels, or nothing at the end.
    fn next_block(&mut self) -> Result<Option<Vec<Vec<i32>>>> {
        let mut output = Vec::with_capacity(self.channels.len());
        while output.len() < self.channels.len() {
            match number(&mut self.bits, 2)? {
                kind @ (0..=3 | command::PREDICTION | command::SILENCE) => {
                    output.push(self.read_samples(kind, output.len())?);
                }
                command::QUIT if output.is_empty() => return Ok(None),
                command::BLOCK_SIZE => {
                    self.block_size = sized(&mut self.bits)?;
                    if self.block_size > MAX_BLOCK {
                        return Err(DAMAGED);
                    }
                }
                command::SHIFT => {
                    self.shift = number(&mut self.bits, 2)?;
                    if self.shift >= self.depth {
                        return Err(DAMAGED);
                    }
                }
                command::BYTES => {
                    for _ in 0..number(&mut self.bits, 5)? {
                        number(&mut self.bits, 8)?;
                    }
                }
                _ => return Err(DAMAGED),
            }
        }
        if output.iter().any(|samples| samples.len() != output[0].len()) {
            return Err(DAMAGED);
        }
        Ok(Some(output))
    }

    fn read_samples(&mut self, kind: u32, channel: usize) -> Result<Vec<i32>> {
        let (bits, size) = (&mut self.bits, self.block_size);
        let Channel { last, means, samples } = &mut self.channels[channel];
        let round = |size: usize| if self.is_old { 0 } else { size as i64 / 2 };
        let sum: i64 = means.iter().map(|&mean| i64::from(mean)).sum();
        let mut mean = ((sum + round(means.len())) / means.len() as i64) as i32;
        if !self.is_old {
            mean >>= self.shift;
        }

        samples.clear();
        samples.extend_from_slice(last);
        let start = last.len();
        let mut factors = Vec::new();
        if kind == command::SILENCE {
            samples.resize(start + size, 0);
        } else {
            let width = number(bits, 3)?;
            if width > 30 {
                return Err(DAMAGED);
            }
            if kind == command::PREDICTION {
                let order = number(bits, 2)? as usize;
                if order > start {
                    return Err(DAMAGED);
                }
                for _ in 0..order {
                    factors.push(signed(bits, FACTOR_SIZE)?);
                }
            }
            // The prediction is for the distance from the mean.
            for sample in &mut samples[start - factors.len()..] {
                *sample = sample.wrapping_sub(mean);
            }
            for i in start..start + size {
                let [a, b, c] = [samples[i - 1], samples[i - 2], samples[i - 3]];
                let expected = match kind {
                    0 => mean,
                    1 => a,
                    2 => a.wrapping_mul(2).wrapping_sub(b),
                    3 => a.wrapping_sub(b).wrapping_mul(3).wrapping_add(c),
                    _ => {
                        let newest = samples[i - factors.len()..].iter().rev();
                        let products = newest.zip(&factors).map(|(&a, &b)| a.wrapping_mul(b));
                        let start = if self.is_old { 0 } else { 1 << FACTOR_SIZE };
                        products.fold(start, i32::wrapping_add) >> FACTOR_SIZE
                    }
                };
                samples.push(signed(bits, width)?.wrapping_add(expected));
            }
            if kind == command::PREDICTION {
                for sample in &mut samples[start..] {
                    *sample = sample.wrapping_add(mean);
                }
            }
        }

        let (_, new) = samples.split_at(start);
        if self.has_means && size > 0 {
            let sum: i64 = new.iter().map(|&sample| i64::from(sample)).sum();
            let mean = ((sum + round(size)) / size as i64) as i32;
            means.remove(0);
            means.push(if self.is_old { mean } else { mean << self.shift });
        }
        last.copy_from_slice(&samples[samples.len() - start..]);

        let unused = 32 - self.depth;
        let finish = |&sample: &i32| (sample << self.shift).wrapping_sub(self.middle);
        Ok(samples[start..].iter().map(|sample| finish(sample) << unused >> unused).collect())
    }
}
