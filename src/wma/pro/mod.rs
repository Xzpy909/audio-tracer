//! WMA Professional.

mod lines;
mod mix;
mod settings;
mod tables;

use super::frames::{DecodeFrame, Frames};
use super::layout::Layout;
use super::transform::{Overlap, Transform};
use super::{Format, Sound};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use lines::{Books, Weights};
use mix::Group;
use settings::Settings;

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    frames: Frames,
    synthesis: Synthesis,
}

/// Turns frames into sound.
#[derive(Clone, Debug)]
struct Synthesis {
    settings: Settings,
    books: Books,
    transform: Transform,
    channels: Vec<Channel>,
    /// The samples at the start of the next frame that are not part of the sound.
    early: usize,
}

#[derive(Clone, Debug)]
struct Channel {
    /// The sizes of the blocks in this frame.
    sizes: Vec<usize>,
    /// How many of them are done, and the sample where the next one starts.
    done: usize,
    start: usize,
    weights: Weights,
    /// Whether the block has any lines for it, and what comes before them.
    has_lines: bool,
    gain: i32,
    /// Up to here, the lines are not mostly 0.
    dense: usize,
    lines: Vec<f32>,
    overlap: Overlap,
}

const RESERVED: DecodeError = DecodeError::Unsupported("a part of WMA Professional");

impl Decoder {
    pub fn new(format: &Format) -> Result<Self> {
        let layout = Layout::new(format, false)?;
        let has_sizes = layout.has_sizes;
        Decoder::with(format, layout, Frames::new(format.block, has_sizes))
    }

    /// Makes a decoder for one stream of XMA.
    pub fn new_xma(format: &Format) -> Result<Self> {
        Decoder::with(format, Layout::xma(format)?, Frames::new_xma(format.block))
    }

    fn with(format: &Format, layout: Layout, frames: Frames) -> Result<Self> {
        let settings = Settings::new(format, layout)?;
        let frame = settings.layout.frame;
        let channel = || Channel {
            sizes: Vec::new(),
            done: 0,
            start: 0,
            weights: Weights::default(),
            has_lines: false,
            gain: 0,
            dense: 0,
            lines: vec![0.0; frame],
            overlap: Overlap::new(frame),
        };
        Ok(Decoder {
            frames,
            synthesis: Synthesis {
                books: Books::new(),
                transform: Transform::new(frame, settings.sizes.len()),
                channels: (0..format.channels).map(|_| channel()).collect(),
                settings,
                early: 0,
            },
        })
    }

    pub fn reset(&mut self) {
        self.frames.reset();
        self.synthesis.forget();
    }

    pub fn decode(&mut self, packet: &[u8], sound: &mut Sound) {
        self.frames.read(packet, &mut self.synthesis, sound);
    }

    pub fn finish(&mut self, sound: &mut Sound) {
        self.frames.finish(&mut self.synthesis, sound);
    }
}

impl DecodeFrame for Synthesis {
    const HAS_END: bool = true;

    fn decode(&mut self, bits: &mut BitReader) -> Result<Vec<Vec<f32>>> {
        let sizes = self.settings.layout.read_sizes(bits, self.channels.len())?;
        for (channel, sizes) in self.channels.iter_mut().zip(sizes) {
            channel.sizes = sizes;
            channel.done = 0;
            channel.start = 0;
            channel.weights.start();
        }
        let count = self.channels.len();
        if count > 1 && bits.flag()? && bits.flag()? {
            // How to play this with fewer speakers
            bits.skip(4 * count * count)?;
        }
        let (start, end) = self.settings.layout.read_range(bits)?;
        let start = start + std::mem::take(&mut self.early);
        while self.read_blocks(bits)? {}
        self.early = start.saturating_sub(self.settings.layout.frame);
        let sound = self.channels.iter_mut().map(|channel| {
            let mut samples = channel.overlap.take();
            if end > samples.len() {
                samples.extend(self.transform.finish(&mut channel.overlap));
            }
            samples.truncate(end);
            samples.drain(..start.min(samples.len()));
            samples
        });
        Ok(sound.collect())
    }

    fn forget(&mut self) {
        self.early = 0;
        for channel in &mut self.channels {
            channel.overlap.clear();
        }
    }
}

impl Synthesis {
    /// Reads the next blocks of the same size at the same place, which can use lines of each other.
    /// The result is false after the last one.
    fn read_blocks(&mut self, bits: &mut BitReader) -> Result<bool> {
        let settings = &self.settings;
        let start = self.channels.iter().map(|channel| channel.start).min().unwrap_or(0);
        if start == settings.layout.frame {
            return Ok(false);
        }
        let next =
            |channel: &Channel| (channel.start == start).then(|| channel.sizes[channel.done]);
        let size = self.channels.iter().find_map(next).unwrap_or(0);
        let members = (0..self.channels.len()).filter(|&i| next(&self.channels[i]) == Some(size));
        let members: Vec<usize> = members.collect();
        let place = (settings.layout.frame / size).ilog2() as usize;
        let bands = settings.sizes[place].edges.len() - 1;

        if bits.flag()? {
            // More settings, which do not exist yet
            let mut count = bits.size(2)?;
            if count == 0 {
                let size = bits.bits(4)?;
                count = bits.size(size)? + 1;
            }
            bits.skip(count)?;
        }
        if bits.flag()? {
            return Err(RESERVED);
        }
        let groups = Group::read_all(bits, &members, self.channels.len(), bands)?;
        for &i in &members {
            self.channels[i].has_lines = bits.flag()?;
        }
        let has_lines = members.iter().any(|&i| self.channels[i].has_lines);
        if has_lines {
            self.read_lines(bits, &members, place, size)?;
        }
        let settings = &self.settings;
        for &i in &members {
            let channel = &mut self.channels[i];
            if !channel.has_lines {
                channel.lines[..size].fill(0.0);
            }
        }
        if has_lines {
            let edges = &settings.sizes[place].edges;
            let mut lines: Vec<&mut [f32]> =
                self.channels.iter_mut().map(|channel| &mut channel.lines[..size]).collect();
            for group in &groups {
                group.mix(&mut lines, edges);
            }
            for &i in &members {
                let channel = &mut self.channels[i];
                let gain = settings.scale / size as f32;
                channel.weights.apply(&mut channel.lines[..size], channel.gain, gain, edges)?;
            }
        }
        for &i in &members {
            let channel = &mut self.channels[i];
            self.transform.add(&mut channel.lines[..size], start, &mut channel.overlap);
            channel.start += size;
            channel.done += 1;
        }
        Ok(true)
    }

    fn read_lines(
        &mut self,
        bits: &mut BitReader,
        members: &[usize],
        place: usize,
        size: usize,
    ) -> Result<()> {
        let settings = &self.settings;
        let has_dense = bits.flag()?;
        for &i in members {
            self.channels[i].dense =
                if has_dense { 4 * bits.size(size.div_ceil(4).ilog2() + 1)? } else { size };
            if self.channels[i].dense > size {
                return Err(DecodeError::Invalid("a block of WMA has too many lines"));
            }
        }
        let step = bits.signed(6)?;
        let mut gain = settings.gain + step;
        if step == -32 || step == 31 {
            // Large steps go on.
            let mut more = 0;
            loop {
                let part = bits.bits(5)? as i32;
                more += part;
                if part < 31 {
                    break;
                }
            }
            gain += if step > 0 { more } else { -more };
        }
        if let [only] = members {
            self.channels[*only].gain = gain;
        } else {
            let size = bits.bits(3)?;
            for &i in members {
                let louder = match bits.flag()? {
                    true if size > 0 => bits.bits(size)? as i32 + 1,
                    true => 1,
                    false => 0,
                };
                self.channels[i].gain = gain + louder;
            }
        }
        for &i in members {
            let channel = &mut self.channels[i];
            let is_first = channel.done == 0;
            channel.weights.read(bits, &self.books, settings, place, is_first)?;
        }
        for &i in members {
            let channel = &mut self.channels[i];
            if channel.has_lines {
                let lines = &mut channel.lines[..size];
                self.books.read_lines(bits, lines, channel.dense, has_dense)?;
            }
        }
        Ok(())
    }
}
