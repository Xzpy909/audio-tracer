//! Cook, the sound of RealAudio from version 6 on, also known as RealAudio G2.
//!
//! [`RealFile`](crate::real::RealFile) reads the files. Packets from other containers are decoded by
//! [`Decoder`].

mod tables;

use crate::bits::BitReader;
use crate::codes::Codes;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use tables::{LEVELS, LINES, LOUDNESS, PLACES, SHARED};

/// The lines of a band.
const BAND: usize = 20;
/// The most bands of a part, with those of both channels.
const MOST: usize = 102;
/// The bits that the lines of a band need in each of the kinds. Kind 7 has none.
const BITS: [i32; 8] = [52, 47, 43, 37, 29, 22, 16, 0];
/// How many lines have a code together.
const TOGETHER: [usize; 7] = [2, 2, 2, 4, 4, 5, 5];
/// How loud the noise is in place of lines that are 0.
const NOISE: [f32; 8] = [0.0, 0.0, 0.0, 0.0, 0.0, 0.176_777, 0.25, std::f32::consts::FRAC_1_SQRT_2];

/// Decodes Cook packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    sample_rate: u32,
    /// In the order of the channels in a packet.
    stored_speakers: Vec<Speaker>,
    speakers: Vec<Speaker>,
    /// The samples of a channel in a packet.
    samples: usize,
    size: usize,
    parts: Vec<Part>,
    tables: Tables,
    random: u32,
}

/// One or two channels, which have their own part of the packets.
#[derive(Clone, Debug)]
struct Part {
    /// The bands of each channel.
    bands: usize,
    /// What both channels have in common, if they do.
    joint: Option<Joint>,
    channels: Vec<Channel>,
}

/// How two channels are stored as one.
#[derive(Clone, Copy, Debug)]
struct Joint {
    /// The first band that both channels share.
    start: usize,
    /// How many bits say where the sound of a band is.
    bits: u32,
}

#[derive(Clone, Debug)]
struct Channel {
    /// Where it is in the frames.
    place: usize,
    /// The second half of the packet before.
    rest: Vec<f32>,
    /// The loudness of the eight parts of the second half, and of what comes after it.
    gains: [i8; 9],
}

#[derive(Clone, Debug)]
struct Tables {
    loudness: Vec<Codes<i8>>,
    places: Vec<Codes<u8>>,
    lines: Vec<Codes<u16>>,
    dct: Dct4,
    window: Vec<f32>,
}

/// Makes codes from their lengths. They are sorted by their length and then by their value.
fn codes<T: Copy + Default>(lengths: &[u8], value: impl Fn(usize) -> T) -> Codes<T> {
    let mut order: Vec<usize> = (0..lengths.len()).filter(|&i| lengths[i] > 0).collect();
    order.sort_by_key(|&i| lengths[i]);
    Codes::new(order.into_iter().map(|i| (lengths[i].into(), value(i))))
}

impl Tables {
    fn new(samples: usize) -> Self {
        let scale = (2.0 / samples as f64).sqrt() / 32768.0;
        let angle = std::f64::consts::PI / (2 * samples) as f64;
        Tables {
            loudness: LOUDNESS.iter().map(|x| codes(x, |i| i as i8 - 12)).collect(),
            places: PLACES.iter().map(|x| codes(x, |i| i as u8)).collect(),
            lines: LINES.iter().map(|x| codes(x, |i| i as u16)).collect(),
            dct: Dct4::new(samples),
            window: (0..samples)
                .map(|i| (((i as f64 + 0.5) * angle).sin() * scale) as f32)
                .collect(),
        }
    }
}

const INVALID: DecodeError = DecodeError::Invalid("the settings of Cook are not possible");

impl Decoder {
    /// Takes what a file says: the sample rate, the number of channels, the bytes of a packet, and the
    /// settings of Cook, which are called extra data or cookie.
    pub fn new(sample_rate: u32, channels: usize, size: usize, settings: &[u8]) -> Result<Self> {
        let mut parts: Vec<Part> = Vec::new();
        let mut speakers = Vec::new();
        let mut samples = 0;
        let mut rest = settings;
        while rest.len() >= 8 {
            let number = |at: usize, count: usize| {
                let bytes = rest.get(at..at + count)?;
                Some(bytes.iter().fold(0, |sum, &byte| sum << 8 | u32::from(byte)))
            };
            let version = number(0, 4).ok_or(INVALID)?;
            let all_samples = number(4, 2).ok_or(INVALID)? as usize;
            let bands = number(6, 2).ok_or(INVALID)? as usize;
            let joint = |start: usize| -> Option<Joint> {
                let joint =
                    Joint { start: number(start, 2)? as usize, bits: number(start + 2, 2)? };
                (joint.start < bands && matches!(joint.bits, 2..=6)).then_some(joint)
            };
            // Each part has as many samples as there are channels in it
            let (count, joint, length) = match version {
                0x100_0001 | 0x100_0002 if channels <= 2 => (channels, None, rest.len()),
                0x100_0003 => (2, Some(joint(12).ok_or(INVALID)?), rest.len()),
                0x200_0000 => {
                    let part_mask = number(16, 4).ok_or(INVALID)?;
                    let count = part_mask.count_ones() as usize;
                    speakers.extend(Speaker::named(part_mask, count));
                    let joint = if count == 2 { Some(joint(12).ok_or(INVALID)?) } else { None };
                    (count, joint, 20)
                }
                _ => return Err(DecodeError::Unsupported("this version of Cook")),
            };
            let first = parts.iter().map(|part: &Part| part.channels.len()).sum::<usize>();
            if !matches!(count, 1 | 2) || first + count > channels {
                return Err(INVALID);
            }
            let part_samples = all_samples / count;
            if samples > 0 && part_samples != samples || !matches!(part_samples, 256 | 512 | 1024) {
                return Err(INVALID);
            }
            samples = part_samples;
            if bands == 0 || bands * BAND > samples || bands > MOST / 2 {
                return Err(INVALID);
            }
            let channels = (0..count).map(|i| Channel {
                place: first + i,
                rest: vec![0.0; samples],
                gains: [0; 9],
            });
            parts.push(Part { bands, joint, channels: channels.collect() });
            rest = &rest[length..];
        }
        if speakers.is_empty() {
            speakers = Speaker::usual(channels);
        }
        let count = parts.iter().map(|part| part.channels.len()).sum::<usize>();
        if parts.is_empty() || count != channels || speakers.len() != channels || size == 0 {
            return Err(INVALID);
        }
        Ok(Decoder {
            sample_rate,
            speakers: Speaker::sorted(&speakers),
            stored_speakers: speakers,
            samples,
            size,
            parts,
            tables: Tables::new(samples),
            random: 1,
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers of the channels, in the order of the frames.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Forgets the packet before. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        for channel in self.parts.iter_mut().flat_map(|part| &mut part.channels) {
            channel.rest.fill(0.0);
            channel.gains = [0; 9];
        }
    }

    /// Decodes a packet. The sound of the first one fades in, as it needs the one before.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let count = self.parts.len();
        let packet = packet
            .get(..self.size)
            .filter(|_| self.size >= count)
            .ok_or(DecodeError::Invalid("a Cook packet is too short"))?;
        // The sizes of all parts but the first are at the end
        let (mut data, sizes) = packet.split_at(self.size - (count - 1));
        let others: usize = sizes.iter().map(|&size| 2 * usize::from(size)).sum();
        let first = data.len().checked_sub(others).ok_or(bits_missing())?;
        let sizes = std::iter::once(first).chain(sizes.iter().map(|&size| 2 * usize::from(size)));
        let mut output = vec![Vec::new(); self.speakers.len()];
        for (part, size) in self.parts.iter_mut().zip(sizes) {
            let (own, rest) = data.split_at(size);
            data = rest;
            part.decode(own, self.samples, &mut self.tables, &mut self.random, &mut output)?;
        }
        Ok(Frame::new(self.sample_rate, &self.stored_speakers, output))
    }
}

fn bits_missing() -> DecodeError {
    DecodeError::Invalid("the sizes in a Cook packet are wrong")
}

impl Part {
    fn decode(
        &mut self,
        data: &[u8],
        samples: usize,
        tables: &mut Tables,
        random: &mut u32,
        output: &mut [Vec<f32>],
    ) -> Result<()> {
        // Channels that have nothing in common have a half of the bytes each
        let count = if self.joint.is_some() { 1 } else { self.channels.len() };
        let size = data.len() / count;
        let bands = self.bands;
        let mut lines = vec![vec![0.0; samples]; self.channels.len()];
        let mut gains = Vec::new();
        for i in 0..count {
            const KEY: [u8; 4] = [0x37, 0xc5, 0x11, 0xf2];
            let data = &data[i * size..][..size];
            let data: Vec<u8> = data.iter().zip(KEY.iter().cycle()).map(|(a, b)| a ^ b).collect();
            let mut bits = BitReader::new(&data);
            gains.push(read_gains(&mut bits)?);
            let Some(joint) = self.joint else {
                let order = Order { bands, start: 0, size: 5, samples };
                read_lines(&mut bits, order, tables, random, &mut lines[i])?;
                continue;
            };
            gains.push(gains[0]);
            let mut places = [0; 20];
            let shared = usize::from(SHARED[joint.start])..=usize::from(SHARED[bands - 1]);
            let has_codes = bits.flag()?;
            for place in &mut places[shared] {
                *place = if has_codes {
                    usize::from(tables.places[joint.bits as usize - 2].read(&mut bits)?)
                } else {
                    bits.size(joint.bits)?
                };
            }
            let mut both = vec![0.0; (bands + joint.start) * BAND];
            let size = match samples {
                0..=256 => 5,
                257..=512 => 6,
                _ => 7,
            };
            let order = Order { bands: bands + joint.start, start: joint.start, size, samples };
            read_lines(&mut bits, order, tables, random, &mut both)?;
            let (left, right) = lines.split_at_mut(1);
            let (left, right) = (left[0].chunks_mut(BAND), right[0].chunks_mut(BAND));
            for (band, (left, right)) in left.zip(right).take(bands).enumerate() {
                if band < joint.start {
                    left.copy_from_slice(&both[2 * band * BAND..][..BAND]);
                    right.copy_from_slice(&both[(2 * band + 1) * BAND..][..BAND]);
                    continue;
                }
                let most = (1 << joint.bits) - 2;
                let place = places[usize::from(SHARED[band])];
                if place > most {
                    return Err(DecodeError::Invalid("a wrong place between the channels in Cook"));
                }
                let (a, b) = (pan(place, most), pan(most - place, most));
                let both = &both[(joint.start + band) * BAND..][..BAND];
                for ((left, right), &both) in left.iter_mut().zip(right).zip(both) {
                    *left = a * both;
                    *right = b * both;
                }
            }
        }
        for ((channel, lines), gains) in self.channels.iter_mut().zip(&mut lines).zip(&gains) {
            output[channel.place] = channel.synthesize(lines, gains, tables);
        }
        Ok(())
    }
}

/// How loud the left channel is in a band that both share.
fn pan(place: usize, most: usize) -> f32 {
    let distance = most as f64 / 2.0 - place as f64;
    let power = 0.5 + distance.signum() * (distance.abs() / (2 * most + 2) as f64).sqrt();
    power.sqrt() as f32
}

/// Reads how the loudness changes in a packet.
fn read_gains(bits: &mut BitReader) -> Result<[i8; 9]> {
    let mut gains = [0; 9];
    let mut count = 0;
    while bits.flag()? {
        count += 1;
    }
    let mut next = 0;
    for _ in 0..count {
        let end = bits.size(3)?;
        let gain = if bits.flag()? { bits.bits(4)? as i8 - 7 } else { -1 };
        while next <= end {
            gains[next] = gain;
            next += 1;
        }
    }
    Ok(gains)
}

/// How the lines of a channel, or of two that share some of them, are stored.
#[derive(Clone, Copy, Debug)]
struct Order {
    bands: usize,
    /// The first band that both share.
    start: usize,
    /// The bits for how many bands are stored with fewer bits than others.
    size: u32,
    /// The samples of a channel in a packet.
    samples: usize,
}

/// Reads the lines in this order.
fn read_lines(
    bits: &mut BitReader,
    Order { bands, start, size, samples }: Order,
    tables: &Tables,
    random: &mut u32,
    lines: &mut [f32],
) -> Result<()> {
    let mut loudness = [0i32; MOST];
    loudness[0] = bits.bits(6)? as i32 - 6;
    for band in 1..bands {
        let table = if band >= 2 * start { band - start } else { band / 2 };
        let more = tables.loudness[table.clamp(1, 13) - 1].read(bits)?;
        loudness[band] = loudness[band - 1] + i32::from(more);
        if loudness[band].abs() > 63 {
            return Err(DecodeError::Invalid("a wrong loudness in Cook"));
        }
    }
    let loudness = &loudness[..bands];
    let raised = bits.size(size)?;
    let kinds = kinds(loudness, bits.remaining() as i32, samples as i32, 1 << size, raised);

    let mut is_over = false;
    for ((lines, &loudness), kind) in lines.chunks_mut(BAND).zip(loudness).zip(kinds) {
        let mut levels = [(0, false); BAND];
        if kind < 7 && !is_over {
            is_over = read_levels(bits, kind, tables, &mut levels).is_err();
        }
        let kind = if is_over { 7 } else { kind };
        let factor = (f64::from(loudness) / 2.0).exp2() as f32;
        for (line, (level, is_negative)) in lines.iter_mut().zip(levels) {
            let (value, is_negative) = if level > 0 && kind < 7 {
                (LEVELS[kind][level], is_negative)
            } else {
                *random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (NOISE[kind], *random >> 31 == 1)
            };
            *line = if is_negative { -value } else { value } * factor;
        }
    }
    Ok(())
}

/// Reads the levels of a band, and if they are negative.
fn read_levels(
    bits: &mut BitReader,
    kind: usize,
    tables: &Tables,
    levels: &mut [(usize, bool); BAND],
) -> Result<()> {
    for levels in levels.chunks_exact_mut(TOGETHER[kind]) {
        let mut code = usize::from(tables.lines[kind].read(bits)?);
        for (level, _) in levels.iter_mut().rev() {
            *level = code % LEVELS[kind].len();
            code /= LEVELS[kind].len();
        }
        for (level, is_negative) in levels {
            *is_negative = *level > 0 && bits.flag()?;
        }
    }
    Ok(())
}

/// Finds out how exactly each band is stored, which follows from the loudness and the bits that are left.
fn kinds(loudness: &[i32], left: i32, samples: i32, size: usize, raised: usize) -> [usize; MOST] {
    let left = if left > samples { samples + (left - samples) * 5 / 8 } else { left };
    let bands = loudness.len();
    let kind = |bias: i32, loudness: i32| ((bias - loudness) >> 1).clamp(0, 7) as usize;
    let needed = |bias: i32| loudness.iter().map(|&x| BITS[kind(bias, x)]).sum::<i32>();
    let mut bias = -32;
    for step in [32, 16, 8, 4, 2, 1] {
        if needed(bias + step) >= left - 32 {
            bias += step;
        }
    }
    // From there, bands get more or fewer bits one after the other
    let mut less: [usize; MOST] = [7; MOST];
    for (kind_of, &loudness) in less.iter_mut().zip(loudness) {
        *kind_of = kind(bias, loudness);
    }
    let mut more = less;
    let (mut needed_less, mut needed_more) = (needed(bias), needed(bias));
    let mut order = [0; 256];
    let (mut first, mut last) = (128, 128);
    for _ in 1..size {
        let weight = |kind: usize, band: usize| bias - loudness[band] - 2 * kind as i32;
        if needed_less + needed_more > 2 * left {
            let found = (0..bands).filter(|&i| less[i] < 7).max_by_key(|&i| weight(less[i], i));
            let Some(band) = found else { break };
            order[last] = band;
            last += 1;
            needed_less -= BITS[less[band]] - BITS[less[band] + 1];
            less[band] += 1;
        } else {
            let found = (0..bands).filter(|&i| more[i] > 0).min_by_key(|&i| weight(more[i], i));
            let Some(band) = found else { break };
            first -= 1;
            order[first] = band;
            needed_more += BITS[more[band] - 1] - BITS[more[band]];
            more[band] -= 1;
        }
    }
    for &band in &order[first..last.min(first + raised)] {
        more[band] = (more[band] + 1).min(7);
    }
    more
}

impl Channel {
    fn synthesize(&mut self, lines: &mut [f32], gains: &[i8; 9], tables: &mut Tables) -> Vec<f32> {
        let size = lines.len();
        let half = size / 2;
        tables.dct.run(lines);
        let window = &tables.window;
        let factor = (f32::from(gains[0])).exp2();
        let mut output: Vec<f32> = (0..size)
            .map(|i| {
                let value = lines[if i < half { half - 1 - i } else { i - half }];
                value * factor * window[i] + self.rest[i]
            })
            .collect();
        for (i, output) in output.chunks_exact_mut(size / 8).enumerate() {
            let (from, to) = (self.gains[i], self.gains[i + 1]);
            let count = output.len() as f32;
            for (k, sample) in output.iter_mut().enumerate() {
                let gain = f32::from(from) + f32::from(to - from) * k as f32 / count;
                *sample *= gain.exp2();
            }
        }
        for (i, rest) in self.rest.iter_mut().enumerate() {
            let value = if i < half { lines[half + i] } else { -lines[size + half - 1 - i] };
            *rest = value * window[size - 1 - i];
        }
        self.gains = *gains;
        output
    }
}
