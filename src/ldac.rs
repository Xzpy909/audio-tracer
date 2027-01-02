//! LDAC, the format of Sony for Bluetooth headphones.
//!
//! ```no_run
//! use audio_tracer::ldac::{Decoder, LdacReader};
//!
//! let file = std::fs::read("calypso.ldac")?;
//! let mut decoder = Decoder::new();
//! for packet in LdacReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::bits::BitReader;
use crate::codes::Codes;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use std::f64::consts::PI;

const NOT_LDAC: DecodeError = DecodeError::Invalid("this is not LDAC");
const DAMAGED: DecodeError = DecodeError::Invalid("an LDAC packet is damaged");
const CUT_OFF: DecodeError = DecodeError::Invalid("an LDAC packet is cut off");

const HEADER_SIZE: usize = 3;

/// The most lines of a channel.
const LINES: usize = 256;
/// The most bands.
const BANDS: usize = 34;

/// Where the bands start, and where the last one ends.
const EDGES: [usize; BANDS + 1] = [
    0, 2, 4, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60, 64, 72, 80, 88, 96,
    112, 128, 144, 160, 176, 192, 208, 224, 240, 256,
];

/// How many bands there are for the number that a packet has, which starts at 2.
const COUNTS: [usize; 15] = [8, 10, 12, 14, 16, 18, 20, 22, 24, 25, 26, 28, 30, 32, 34];

/// What is taken away from the scales of the bands.
const CURVES: [[i32; BANDS]; 8] = [
    [
        1, 0, 0, 1, 1, 1, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7,
        7, 8, 8, 8,
    ],
    [
        0, 1, 1, 2, 3, 4, 4, 4, 4, 5, 6, 6, 6, 6, 6, 7, 7, 7, 7, 7, 7, 7, 8, 8, 8, 9, 10, 10, 11,
        11, 12, 12, 12, 12,
    ],
    [
        0, 1, 1, 2, 3, 3, 3, 3, 3, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 6, 6, 6, 7, 8, 9, 9, 10,
        10, 11, 11, 11,
    ],
    [
        0, 1, 3, 4, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 8, 8, 8, 8, 9, 9, 9,
        10, 10, 10, 10,
    ],
    [
        0, 1, 3, 4, 5, 5, 6, 7, 7, 8, 8, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11, 11, 11, 12, 12, 12,
        12, 12, 12, 13, 13, 13, 13, 13,
    ],
    [
        1, 0, 1, 2, 2, 3, 3, 4, 4, 5, 6, 7, 7, 8, 8, 8, 9, 9, 9, 9, 9, 10, 10, 10, 10, 10, 10, 10,
        11, 11, 11, 11, 11, 11,
    ],
    [
        0, 0, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 5, 5, 6, 7, 7, 7, 8,
        9, 9, 9, 9,
    ],
    [
        0, 0, 1, 2, 3, 4, 4, 5, 5, 6, 7, 7, 8, 8, 8, 8, 9, 9, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11,
        11, 12, 12, 12, 12, 12,
    ],
];

/// The codes for the changes from band to band, for scales with 3 to 6 bits: the length of each one, and
/// the change. They are in the order of the codes.
const SCALES: [&[(u32, u8)]; 4] = [
    &[(2, 0), (2, 1), (2, 7), (3, 6), (4, 2), (5, 5), (6, 3), (6, 4)],
    &[
        (4, 2),
        (4, 14),
        (8, 11),
        (8, 10),
        (8, 9),
        (8, 6),
        (8, 7),
        (8, 8),
        (7, 5),
        (5, 13),
        (5, 3),
        (6, 12),
        (6, 4),
        (2, 0),
        (2, 1),
        (2, 15),
    ],
    &[
        (3, 31),
        (3, 1),
        (7, 26),
        (7, 7),
        (8, 20),
        (8, 21),
        (8, 23),
        (8, 22),
        (5, 29),
        (4, 30),
        (5, 4),
        (8, 11),
        (8, 24),
        (8, 9),
        (8, 10),
        (6, 6),
        (7, 25),
        (8, 19),
        (8, 12),
        (6, 27),
        (8, 18),
        (8, 13),
        (8, 16),
        (8, 17),
        (8, 14),
        (8, 15),
        (7, 8),
        (2, 0),
        (5, 5),
        (5, 28),
        (4, 3),
        (3, 2),
    ],
    &[
        (3, 0),
        (3, 1),
        (4, 2),
        (4, 3),
        (4, 61),
        (4, 62),
        (4, 63),
        (5, 4),
        (5, 5),
        (5, 58),
        (5, 59),
        (5, 60),
        (6, 6),
        (6, 7),
        (6, 8),
        (6, 56),
        (6, 57),
        (7, 9),
        (7, 10),
        (7, 53),
        (7, 54),
        (7, 55),
        (8, 11),
        (8, 12),
        (8, 13),
        (8, 14),
        (8, 15),
        (8, 16),
        (8, 17),
        (8, 18),
        (8, 19),
        (8, 20),
        (8, 21),
        (8, 22),
        (8, 23),
        (8, 24),
        (8, 25),
        (8, 26),
        (8, 27),
        (8, 28),
        (8, 29),
        (8, 30),
        (8, 31),
        (8, 32),
        (8, 33),
        (8, 34),
        (8, 35),
        (8, 36),
        (8, 37),
        (8, 38),
        (8, 39),
        (8, 40),
        (8, 41),
        (8, 42),
        (8, 43),
        (8, 44),
        (8, 45),
        (8, 46),
        (8, 47),
        (8, 48),
        (8, 49),
        (8, 50),
        (8, 51),
        (8, 52),
    ],
];

/// The codes for the changes from the first channel to the second one, for 2 to 5 bits.
const DIFFERENCES: [&[(u32, u8)]; 4] = [
    &[(1, 0), (2, 3), (2, 1)],
    &[(3, 1), (5, 2), (6, 5), (6, 3), (4, 6), (2, 7), (1, 0)],
    &[
        (3, 15),
        (3, 1),
        (4, 2),
        (6, 13),
        (6, 12),
        (7, 5),
        (8, 6),
        (8, 10),
        (8, 9),
        (8, 7),
        (7, 11),
        (4, 14),
        (5, 3),
        (5, 4),
        (1, 0),
    ],
    &[
        (3, 0),
        (4, 5),
        (4, 6),
        (4, 4),
        (4, 7),
        (8, 14),
        (8, 17),
        (8, 16),
        (8, 18),
        (8, 19),
        (8, 15),
        (7, 11),
        (6, 30),
        (7, 12),
        (7, 29),
        (4, 2),
        (5, 9),
        (7, 28),
        (7, 27),
        (6, 10),
        (4, 8),
        (3, 1),
        (4, 3),
        (7, 25),
        (7, 26),
        (7, 24),
        (7, 23),
        (7, 22),
        (7, 21),
        (7, 13),
        (7, 20),
        (3, 31),
    ],
];

/// What the start of a packet says.
#[derive(Clone, Copy, Debug)]
struct Header {
    sample_rate: u32,
    /// The samples of a frame.
    samples: usize,
    /// How many blocks there are, and the channels of each one.
    blocks: usize,
    channels: usize,
    /// The bytes after the start.
    size: usize,
}

impl Header {
    fn read(packet: &[u8]) -> Result<Self> {
        let &[sync, settings, size] = packet.first_chunk().ok_or(NOT_LDAC)?;
        let (sample_rate, samples) = match settings >> 5 {
            _ if sync != 0xaa => return Err(NOT_LDAC),
            0 => (44100, 128),
            1 => (48000, 128),
            2 => (88200, 256),
            3 => (96000, 256),
            _ => return Err(DecodeError::Unsupported("this sample rate of LDAC")),
        };
        let (blocks, channels) = match settings >> 3 & 3 {
            0 => (1, 1),
            1 => (2, 1),
            2 => (1, 2),
            _ => return Err(NOT_LDAC),
        };
        let size = (usize::from(settings & 7) << 6 | usize::from(size >> 2)) + 1;
        Ok(Header { sample_rate, samples, blocks, channels, size })
    }
}

/// Finds the packets of a file or a stream in memory.
#[derive(Clone, Debug)]
pub struct LdacReader<'a> {
    file: &'a [u8],
}

impl<'a> LdacReader<'a> {
    /// Starts at the first packet.
    pub fn new(file: &'a [u8]) -> Self {
        LdacReader { file }
    }
}

impl<'a> Iterator for LdacReader<'a> {
    type Item = Result<&'a [u8]>;

    /// Gives one packet. What is not one gives an error, and the next packet comes after it.
    fn next(&mut self) -> Option<Self::Item> {
        let size = |file: &[u8]| Header::read(file).map(|header| HEADER_SIZE + header.size);
        let error = match size(self.file) {
            _ if self.file.is_empty() => return None,
            Ok(size) if size <= self.file.len() => {
                let (packet, rest) = self.file.split_at(size);
                self.file = rest;
                return Some(Ok(packet));
            }
            Ok(_) => CUT_OFF,
            Err(error) => error,
        };
        // A packet ends at the start of another one, or at the end.
        let length = self.file.len();
        let is_packet = |&at: &usize| {
            let end = size(&self.file[at..]).map_or(usize::MAX, |size| at + size);
            end == length || end < length && size(&self.file[end..]).is_ok()
        };
        let start = (1..length).find(is_packet).unwrap_or(length);
        self.file = &self.file[start..];
        Some(Err(error))
    }
}

/// Decodes LDAC packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    scales: [Codes<u8>; 4],
    differences: [Codes<u8>; 4],
    /// For 128 and 256 samples.
    transforms: [Dct4; 2],
    windows: [Vec<f32>; 2],
    /// The second half of the last frame of each channel. It is empty at the start.
    overlap: Vec<Vec<f32>>,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

impl Decoder {
    /// Makes a decoder. Everything else is in the packets.
    pub fn new() -> Self {
        Decoder {
            scales: SCALES.map(|codes| Codes::new(codes.iter().copied())),
            differences: DIFFERENCES.map(|codes| Codes::new(codes.iter().copied())),
            transforms: [128, 256].map(Dct4::new),
            windows: [128, 256].map(window),
            overlap: Vec::new(),
        }
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.overlap.clear();
    }

    /// Decodes a packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let result = self.decode_packet(packet);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn decode_packet(&mut self, packet: &[u8]) -> Result<Frame> {
        let header = Header::read(packet)?;
        let data = packet.get(HEADER_SIZE..HEADER_SIZE + header.size).ok_or(CUT_OFF)?;
        let mut bits = BitReader::new(data);
        let mut channels = Vec::new();
        for _ in 0..header.blocks {
            self.read_block(&mut bits, &header, &mut channels)?;
            bits.skip(bits.remaining() % 8)?;
        }
        // All of these can only change at the start of a new stream.
        if self.overlap.len() != channels.len() || self.overlap[0].len() != header.samples {
            self.overlap = vec![vec![0.0; header.samples]; channels.len()];
        }
        let which = usize::from(header.samples == 256);
        let window = &self.windows[which];
        for (lines, overlap) in channels.iter_mut().zip(&mut self.overlap) {
            lines.truncate(header.samples);
            self.transforms[which].run(lines);
            let half = header.samples / 2;
            let mut next = vec![0.0; header.samples];
            for i in 0..half {
                // The first half of the frame is odd around its middle, and the second one even.
                let (early, late) = (lines[half + i], lines[half - 1 - i]);
                next[i] = -late * window[2 * half - 1 - i];
                next[2 * half - 1 - i] = -late * window[i];
                overlap[i] += early * window[i];
                overlap[2 * half - 1 - i] -= early * window[2 * half - 1 - i];
            }
            lines.copy_from_slice(overlap);
            *overlap = next;
        }
        let speakers = Speaker::usual(channels.len());
        Ok(Frame::new(header.sample_rate, &speakers, channels))
    }

    /// Reads the lines of one or two channels.
    fn read_block(
        &self,
        bits: &mut BitReader,
        header: &Header,
        channels: &mut Vec<Vec<f32>>,
    ) -> Result<()> {
        let count = *COUNTS.get(bits.size(4)?).ok_or(DAMAGED)?;
        if EDGES[count] > header.samples {
            return Err(DAMAGED);
        }
        if bits.flag()? {
            return Err(DecodeError::Unsupported("an LDAC packet with more settings"));
        }
        let shares = Shares::read(bits)?;
        let mut first: Option<[i32; BANDS]> = None;
        for _ in 0..header.channels {
            let scales = self.read_scales(bits, count, first.as_ref())?;
            first.get_or_insert(scales);
            channels.push(read_lines(bits, &scales[..count], &shares)?);
        }
        Ok(())
    }

    /// Reads the scale of each band, which is an exponent. `first` has the ones of the first channel.
    fn read_scales(
        &self,
        bits: &mut BitReader,
        count: usize,
        first: Option<&[i32; BANDS]>,
    ) -> Result<[i32; BANDS]> {
        let is_other = bits.flag()?;
        let kind = bits.size(2)?;
        let mut scales = [0; BANDS];
        if let (true, Some(first)) = (is_other, first) {
            let half = 2 << kind;
            for (scale, first) in scales[..count].iter_mut().zip(first) {
                let difference = i32::from(self.differences[kind].read(bits)?);
                *scale = first + if difference < half { difference } else { difference - 2 * half };
            }
        } else if is_other && kind == 3 {
            for scale in &mut scales[..count] {
                *scale = bits.bits(5)? as i32;
            }
        } else {
            let offset = bits.bits(5)? as i32;
            let curve = &CURVES[bits.size(3)?];
            let size = if is_other { 2 } else { 3 } + kind as u32;
            let mut last = bits.bits(size)?;
            for (i, scale) in scales[..count].iter_mut().enumerate() {
                if i > 0 {
                    last = if is_other {
                        bits.bits(size)?
                    } else {
                        let change: u8 = self.scales[kind].read(bits)?;
                        (last + u32::from(change)) % (1 << size)
                    };
                }
                *scale = last as i32 + offset - curve[i];
            }
        }
        if scales.iter().all(|scale| (0..32).contains(scale)) {
            Ok(scales)
        } else {
            Err(DAMAGED)
        }
    }
}

/// How the bits are shared between the bands.
struct Shares {
    /// 0, or how much the scale counts.
    mode: u32,
    /// What is taken away from the scale of each band.
    less: [i32; BANDS],
    /// This many bands at the start get one more.
    more: usize,
}

impl Shares {
    fn read(bits: &mut BitReader) -> Result<Self> {
        let mode = bits.bits(2)?;
        let (start, end, low, high);
        if mode == 0 {
            (start, end) = (bits.size(6)?, bits.size(6)? + 1);
            (low, high) = (bits.bits(5)? as i32, bits.bits(5)? as i32);
        } else {
            (start, end) = (bits.size(5)?, 26);
            (low, high) = (bits.bits(5)? as i32, 31);
        }
        let mut less = [low; BANDS];
        less.iter_mut().skip(end).for_each(|less| *less = high);
        // Between the two places, it goes smoothly from one to the other.
        let length = end.saturating_sub(start) as f64;
        for (i, less) in less.iter_mut().take(end).skip(start).enumerate() {
            let place = (i as f64 + 0.5) / length - 0.5;
            let part = (256.0 / (1.0 + (-8.0 * place).exp())).round().min(255.0) as i32;
            if high != low {
                *less += (((part * ((high - low).abs() - 1)) >> 8) + 1) * (high - low).signum();
            }
        }
        Ok(Shares { mode, less, more: bits.size(5)? })
    }

    /// The size of the numbers in each band, and of the ones that make them more exact.
    fn sizes(&self, scales: &[i32]) -> [(u32, u32); BANDS] {
        let mut sizes = [(0, 0); BANDS];
        for (i, &scale) in scales.iter().enumerate() {
            let mut size = scale - self.less[i];
            if self.mode > 0 {
                // A band that is louder than the ones next to it gets more.
                let step = |other: Option<&i32>| other.map_or(0, |o| (scale - o - 1).clamp(0, 5));
                size += step(i.checked_sub(1).map(|i| &scales[i])) + step(scales.get(i + 1));
                if size > 0 {
                    size = [8, 4, 3, 2][self.mode as usize] * size / 8;
                }
            }
            let size = size.max(1) + i32::from(i < self.more);
            sizes[i] = (size.min(15) as u32, (size - 15).clamp(0, 15) as u32);
        }
        sizes
    }
}

/// Reads the lines of a channel.
fn read_lines(bits: &mut BitReader, scales: &[i32], shares: &Shares) -> Result<Vec<f32>> {
    let sizes = shares.sizes(scales);
    let mut lines = vec![0.0; LINES];
    // The largest number with a sign and this many more bits
    let largest = |size: u32| ((1u32 << size) as f32) - 0.5;
    let bands = EDGES.windows(2).zip(&sizes).zip(scales);
    // All samples count as whole numbers with 16 bits.
    let gain = |scale: i32| 2f32.powi(scale - 15 - 15);
    for ((edges, &(size, _)), &scale) in bands.clone() {
        let gain = gain(scale) / largest(size);
        let lines = &mut lines[edges[0]..edges[1]];
        if size > 1 {
            for line in lines {
                *line = bits.signed(size + 1)? as f32 * gain;
            }
            continue;
        }
        // Two or four lines in one number, where each is -1, 0 or 1
        let count = lines.len().min(4);
        for lines in lines.chunks_exact_mut(count) {
            let mut number = bits.bits(if count == 2 { 3 } else { 7 })?;
            // Two lines are never both 0, so that has no code.
            number += u32::from(count == 2 && number >= 4);
            for line in lines.iter_mut().rev() {
                *line = (number % 3) as f32 - 1.0;
                number /= 3;
            }
            if number > 0 {
                return Err(DAMAGED);
            }
            lines.iter_mut().for_each(|line| *line *= gain);
        }
    }
    for ((edges, &(_, size)), &scale) in bands {
        if size == 0 {
            continue;
        }
        let gain = gain(scale) / (largest(size) * 65535.0 * (255.0 / 256.0));
        for line in &mut lines[edges[0]..edges[1]] {
            *line += bits.signed(size + 1)? as f32 * gain;
        }
    }
    Ok(lines)
}

/// The rising half of the window. The encoder has the square of a sine, and this undoes it.
fn window(size: usize) -> Vec<f32> {
    let rise = |i: usize| ((i as f64 + 0.5) * PI / (2 * size) as f64).sin().powi(2);
    let window = (0..size).map(|i| {
        let (up, down) = (rise(i), rise(size - 1 - i));
        (up / (up * up + down * down)) as f32
    });
    window.collect()
}
