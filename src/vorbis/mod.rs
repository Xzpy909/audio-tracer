//! Vorbis, the format of most `.ogg` files.
//!
//! [`OggFile`] plays a whole file. For Matroska and WebM, a demuxer gives the packets for
//! [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("moonforge.ogg")?;
//! let ogg = audio_tracer::vorbis::OggFile::new(&file)?;
//! println!("{} Hz, {:?}", ogg.sample_rate(), ogg.tags().get("TITLE"));
//! for frame in ogg.frames() {
//!     let samples = frame?.to_interleaved();
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod bits;
mod codebook;
mod file;
mod floor;
mod residue;
mod setup;

pub use file::{OggFile, Tags};

use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use bits::BitReader;
use setup::Setup;
use std::f64::consts::PI;
use std::sync::Arc;

/// Decodes the packets of a stream, one after the other.
#[derive(Clone, Debug)]
pub struct Decoder {
    head: Head,
    setup: Arc<Setup>,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
    /// The transforms and the rising half of the windows, for short and long blocks.
    transforms: [Dct4; 2],
    slopes: [Vec<f32>; 2],
    /// The second half of the last block of each channel. It is empty at the start.
    overlaps: Vec<Vec<f32>>,
    space: Vec<f32>,
}

/// What the first packet of a stream says.
#[derive(Clone, Copy, Debug)]
struct Head {
    channels: usize,
    sample_rate: u32,
    /// The sizes of short and long blocks.
    blocks: [usize; 2],
}

impl Head {
    fn read(packet: &[u8]) -> Result<Self> {
        if packet.get(..7) != Some(b"\x01vorbis") {
            return Err(DecodeError::Invalid("this is not Vorbis"));
        }
        let mut bits = BitReader::new(&packet[7..]);
        if bits.bits(32)? != 0 {
            return Err(DecodeError::Unsupported("a new version of Vorbis"));
        }
        let channels = bits.size(8)?;
        let sample_rate = bits.bits(32)?;
        // Three bitrates, which are only a hint
        bits.skip(96)?;
        let blocks = [1 << bits.size(4)?, 1 << bits.size(4)?];
        if channels == 0
            || sample_rate == 0
            || !(64..=8192).contains(&blocks[0])
            || !(blocks[0]..=8192).contains(&blocks[1])
            || !bits.flag()?
        {
            return Err(DecodeError::Invalid("the settings of a Vorbis stream are not possible"));
        }
        Ok(Head { channels, sample_rate, blocks })
    }
}

impl Decoder {
    /// Makes a decoder from the first and the third packet of a stream. The second one only has
    /// tags.
    pub fn new(head: &[u8], setup: &[u8]) -> Result<Self> {
        let head = Head::read(head)?;
        let setup = Setup::read(setup, head.channels, head.sample_rate, head.blocks)?;
        let slope = |block: usize| -> Vec<f32> {
            let half = block / 2;
            let angle = |i| ((i as f64 + 0.5) / half as f64 * PI / 2.0).sin();
            (0..half).map(|i| (PI / 2.0 * angle(i).powi(2)).sin() as f32).collect()
        };
        let stored = speakers(head.channels);
        Ok(Decoder {
            head,
            setup: Arc::new(setup),
            speakers: Speaker::sorted(&stored),
            stored,
            transforms: head.blocks.map(|block| Dct4::new(block / 2)),
            slopes: head.blocks.map(slope),
            overlaps: vec![Vec::new(); head.channels],
            space: Vec::new(),
        })
    }

    /// Makes a decoder from the settings in a container, where the first three packets are
    /// together. Matroska calls this `CodecPrivate`.
    pub fn from_container(config: &[u8]) -> Result<Self> {
        const BAD: DecodeError =
            DecodeError::Invalid("the settings of a Vorbis stream are cut off");
        let (&count, mut rest) = config.split_first().ok_or(BAD)?;
        if count != 2 {
            return Err(BAD);
        }
        let mut sizes = [0; 2];
        for size in &mut sizes {
            loop {
                let (&part, after) = rest.split_first().ok_or(BAD)?;
                rest = after;
                *size += usize::from(part);
                if part < 255 {
                    break;
                }
            }
        }
        let (head, rest) = rest.split_at_checked(sizes[0]).ok_or(BAD)?;
        let (_, setup) = rest.split_at_checked(sizes[1]).ok_or(BAD)?;
        Decoder::new(head, setup)
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.head.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.overlaps.iter_mut().for_each(Vec::clear);
    }

    /// Decodes a packet.
    ///
    /// The frame of the first packet is empty, because every packet overlaps with the one before.
    /// The number of samples is not always the same.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let result = self.decode_block(packet);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn decode_block(&mut self, packet: &[u8]) -> Result<Frame> {
        // An empty packet repeats nothing and has no sound.
        let setup = Arc::clone(&self.setup);
        let bits = &mut BitReader::new(packet);
        if bits.flag()? {
            return Err(DecodeError::Invalid("a Vorbis packet has no sound"));
        }
        let mode = bits.size(bits::length(setup.modes.len() - 1))?;
        let mode = setup.modes.get(mode).ok_or(DecodeError::Invalid("a Vorbis mode is missing"))?;
        if mode.long {
            // The sizes of the blocks around this one, which are known anyway
            bits.skip(2)?;
        }
        let mapping = &setup.mappings[mode.mapping];
        let half = self.head.blocks[usize::from(mode.long)] / 2;

        // The shape of the spectrum of each channel, and then what it is multiplied with
        let mut shapes = vec![vec![0.0; half]; self.head.channels];
        let shaped: Vec<bool> = shapes
            .iter_mut()
            .zip(&mapping.channels)
            .map(|(shape, &part)| {
                let floor = &setup.floors[mapping.parts[part].0];
                floor.decode(bits, &setup.books, mode.long, shape)
            })
            .collect();
        let mut has_lines = shaped.clone();
        for &(a, b) in &mapping.couples {
            let either = has_lines[a] || has_lines[b];
            (has_lines[a], has_lines[b]) = (either, either);
        }
        let mut spectra = vec![vec![0.0; half]; self.head.channels];
        for (part, &(_, residue)) in mapping.parts.iter().enumerate() {
            let mut together: Vec<Option<&mut [f32]>> = spectra
                .iter_mut()
                .zip(&has_lines)
                .zip(&mapping.channels)
                .filter(|(_, &of)| of == part)
                .map(|((spectrum, &used), _)| used.then_some(&mut spectrum[..]))
                .collect();
            let residue = &setup.residues[residue];
            residue.decode(bits, &setup.books, &mut together, half, &mut self.space);
        }
        for &(a, b) in mapping.couples.iter().rev() {
            let [a, b] = spectra.get_disjoint_mut([a, b]).expect("the setup was checked");
            for (a, b) in a.iter_mut().zip(b) {
                (*a, *b) = split(*a, *b);
            }
        }

        let mut channels = Vec::with_capacity(self.head.channels);
        for (((spectrum, shape), shaped), overlap) in
            spectra.iter_mut().zip(&shapes).zip(shaped).zip(&mut self.overlaps)
        {
            if shaped {
                spectrum.iter_mut().zip(shape).for_each(|(line, factor)| *line *= factor);
                if !spectrum.iter().all(|line| line.abs() < 1e15) {
                    return Err(DecodeError::Invalid("a Vorbis packet is far too loud"));
                }
                self.transforms[usize::from(mode.long)].run(spectrum);
            } else {
                spectrum.fill(0.0);
            }
            channels.push(join(overlap, spectrum, &self.slopes, self.head.blocks));
            // The second half of the block. It is the same again from its middle, in reverse.
            let (low, _) = spectrum.split_at(half / 2);
            overlap.clear();
            overlap.extend(low.iter().rev().chain(low).map(|sample| -sample));
        }
        Ok(Frame::new(self.head.sample_rate, &self.stored, channels))
    }
}

/// Adds the first half of a block to the second half of the last one. `core` is the output of the
/// transform. The result goes from the middle of the last block to the middle of this one.
fn join(last: &[f32], core: &[f32], slopes: &[Vec<f32>; 2], blocks: [usize; 2]) -> Vec<f32> {
    if last.is_empty() {
        return Vec::new();
    }
    let half = core.len();
    let slope = &slopes[usize::from(last.len().min(half) > blocks[0] / 2)];
    let width = slope.len();
    // Both parts have the slope in their middle. The longer one is flat next to it.
    let mut output = vec![0.0; (last.len() + half) / 2];
    let before = (last.len() - width) / 2;
    output[..before].copy_from_slice(&last[..before]);
    let high = &core[half / 2..];
    let this = |i: usize| if i < half / 2 { high[i] } else { -high[half - 1 - i] };
    let skipped = (half - width) / 2;
    for i in 0..width {
        output[before + i] = last[before + i] * slope[width - 1 - i] + this(skipped + i) * slope[i];
    }
    for (i, sample) in output.iter_mut().enumerate().skip(before + width) {
        *sample = this(skipped + i - before);
    }
    output
}

/// Turns a pair of coupled lines into the lines of its channels.
#[inline]
fn split(size: f32, angle: f32) -> (f32, f32) {
    match (size > 0.0, angle > 0.0) {
        (true, true) => (size, size - angle),
        (true, false) => (size + angle, size),
        (false, true) => (size, size + angle),
        (false, false) => (size - angle, size),
    }
}

/// The order of channels in Vorbis.
fn speakers(channels: usize) -> Vec<Speaker> {
    use Speaker::*;
    let speakers: &[Speaker] = match channels {
        3 => &[FrontLeft, FrontCenter, FrontRight],
        5 => &[FrontLeft, FrontCenter, FrontRight, BackLeft, BackRight],
        6 => &[FrontLeft, FrontCenter, FrontRight, BackLeft, BackRight, LowFrequency],
        7 => &[FrontLeft, FrontCenter, FrontRight, SideLeft, SideRight, BackCenter, LowFrequency],
        8 => &[
            FrontLeft,
            FrontCenter,
            FrontRight,
            SideLeft,
            SideRight,
            BackLeft,
            BackRight,
            LowFrequency,
        ],
        _ => return Speaker::usual(channels),
    };
    speakers.to_vec()
}
