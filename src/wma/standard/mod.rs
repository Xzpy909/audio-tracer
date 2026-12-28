//! WMA Standard, versions 1 and 2.

mod block;
mod noise;
mod settings;
mod tables;

use super::joined::Joined;
use super::transform::{Overlap, Transform};
use super::{Format, Sound};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use block::{Books, Channel};
use noise::Noise;
use settings::Settings;

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    settings: Settings,
    books: Books,
    transform: Transform,
    noise: Noise,
    channels: Vec<Channel>,
    overlaps: Vec<Overlap>,
    /// The start of the last frame. The end is in the next packet.
    joined: Joined,
    /// The size of the next block, as the steps from the largest size down. After the start of a
    /// packet it is not known.
    next_size: Option<usize>,
    /// The number that the next packet should have.
    sequence: Option<u32>,
}

impl Decoder {
    pub fn new(format: &Format) -> Result<Self> {
        let settings = Settings::new(format)?;
        Ok(Decoder {
            books: Books::new(settings.class),
            transform: Transform::new(settings.frame, settings.sizes.len()),
            noise: Noise::default(),
            channels: vec![Channel::new(settings.frame); format.channels],
            overlaps: vec![Overlap::new(settings.frame); format.channels],
            joined: Joined::default(),
            next_size: None,
            sequence: None,
            settings,
        })
    }

    /// How many samples come before the sound.
    pub fn delay(&self) -> usize {
        2 * self.settings.frame
    }

    pub fn reset(&mut self) {
        self.noise = Noise::default();
        self.channels.fill(Channel::new(self.settings.frame));
        self.overlaps.iter_mut().for_each(Overlap::clear);
        self.joined.clear();
        self.next_size = None;
        self.sequence = None;
    }

    pub fn decode(&mut self, packet: &[u8], sound: &mut Sound) {
        let mut bits = BitReader::new(packet);
        if !self.settings.has_reservoir {
            self.next_size = None;
            sound.push(self.frame(&mut bits));
        } else if let Err(error) = self.read(&mut bits, sound) {
            self.joined.clear();
            sound.push(Err(error));
        }
    }

    /// The last packet does not say if its last frame is complete, so this tries it.
    pub fn finish(&mut self, sound: &mut Sound) {
        if !self.joined.is_empty() {
            sound.extend(self.frame_across(&mut BitReader::new(&[]), 0).ok().map(Ok));
        }
        // The last block goes on for half a frame.
        let rest = self.overlaps.iter_mut().map(|overlap| self.transform.finish(overlap));
        sound.push(Ok(rest.collect()));
    }

    /// Reads a packet with frames that can go on in the next one.
    fn read(&mut self, bits: &mut BitReader, sound: &mut Sound) -> Result<()> {
        let sequence = bits.bits(4)?;
        let starts = bits.bits(4)?;
        let carried = bits.size(self.settings.carried_bits)?;
        if self.sequence.is_some_and(|expected| expected != sequence) {
            self.joined.clear();
        }
        self.sequence = Some((sequence + 1) % 16);
        if carried > bits.remaining() {
            return Err(DecodeError::Invalid("a frame of WMA is longer than its packet"));
        }
        if self.joined.is_empty() {
            bits.skip(carried)?;
        } else if starts == 0 && carried == bits.remaining() {
            // The frame needs one more packet.
            return self.joined.add(bits, carried);
        } else {
            let frame = self.frame_across(bits, carried);
            sound.push(frame);
        }
        self.next_size = None;
        for _ in 1..starts {
            let frame = self.frame(bits)?;
            sound.push(Ok(frame));
        }
        if starts > 0 {
            self.joined.add(bits, bits.remaining())?;
        }
        Ok(())
    }

    /// Decodes the frame that started in the packet before.
    fn frame_across(&mut self, bits: &mut BitReader, carried: usize) -> Result<Vec<Vec<f32>>> {
        let mut joined = std::mem::take(&mut self.joined);
        joined.add(bits, carried)?;
        let frame = self.frame(&mut joined.bits());
        joined.clear();
        self.joined = joined;
        frame
    }

    /// Decodes a frame. If this fails, the sound is silent there.
    fn frame(&mut self, bits: &mut BitReader) -> Result<Vec<Vec<f32>>> {
        let result = self.blocks(bits);
        let frame = self.overlaps.iter_mut().map(Overlap::take).collect();
        if result.is_err() {
            self.overlaps.iter_mut().for_each(Overlap::clear);
            self.next_size = None;
        }
        result.map(|()| frame)
    }

    fn blocks(&mut self, bits: &mut BitReader) -> Result<()> {
        let mut start = 0;
        while start < self.settings.frame {
            let place = self.read_size(bits)?;
            let size = self.settings.frame >> place;
            if start + size > self.settings.frame {
                return Err(DecodeError::Invalid("the blocks of WMA are longer than a frame"));
            }
            self.block(bits, place, start)?;
            start += size;
        }
        Ok(())
    }

    /// Reads the size of a block, as the steps from the largest size down.
    fn read_size(&mut self, bits: &mut BitReader) -> Result<usize> {
        let count = self.settings.sizes.len();
        if count == 1 {
            return Ok(0);
        }
        let mut read = || match bits.size(self.settings.size_bits)? {
            size if size < count => Ok(size),
            _ => Err(DecodeError::Invalid("a block of WMA has a size that does not exist")),
        };
        let now = match self.next_size {
            Some(size) => size,
            None => {
                // The block before is already known.
                read()?;
                read()?
            }
        };
        self.next_size = Some(read()?);
        Ok(now)
    }

    fn block(&mut self, bits: &mut BitReader, place: usize, start: usize) -> Result<()> {
        let is_joint = self.channels.len() == 2 && bits.flag()?;
        for channel in &mut self.channels {
            channel.is_coded = bits.flag()?;
        }
        if self.channels.iter().any(|channel| channel.is_coded) {
            let settings = &self.settings;
            block::read(bits, settings, &self.books, place, is_joint, &mut self.channels)?;
        }
        let size = self.settings.frame >> place;
        for channel in &mut self.channels {
            channel.fill(&self.settings, place, &mut self.noise)?;
        }
        if let ([left, right], true) = (&mut self.channels[..], is_joint) {
            for (left, right) in left.lines[..size].iter_mut().zip(&mut right.lines) {
                (*left, *right) = (*left + *right, *left - *right);
            }
        }
        for (channel, overlap) in self.channels.iter_mut().zip(&mut self.overlaps) {
            self.transform.add(&mut channel.lines[..size], start, overlap);
        }
        Ok(())
    }
}
