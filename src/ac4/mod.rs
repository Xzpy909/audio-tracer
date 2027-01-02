//! AC-4, a format of Dolby for television and streaming (ETSI TS 103 190).
//!
//! [`Ac4File`] opens `.ac4` files and MP4 files. Packets from other containers are decoded by
//! [`Decoder`]. A packet can have several versions of the sound ("presentations"), such as languages.
//! The first one is decoded, and its parts are mixed.
//!
//! ```no_run
//! let file = std::fs::read("calypso.ac4")?;
//! for frame in audio_tracer::ac4::Ac4File::new(&file)?.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

// This follows ETSI TS 103 190-1 V1.4.1 and TS 103 190-2 V1.3.1. In some places, the text can be read in
// more than one way, or has an error. There, it was compared with the sound of another decoder.

mod acpl;
mod aspx;
mod element;
mod high;
mod inverse;
mod resample;
mod spectrum;
mod tables;
mod toc;

use crate::ac3::filter_bank::{Analysis, Bands, Synthesis, BANDS};
use crate::bits::BitReader;
use crate::crc::crc16;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::mp4;
use acpl::{Splitter, Spreader};
use element::{
    Coding, Control, Coupling, Parser, A, B, C, D, E, F, G, H, I, J, K, L, LOW, M, PLACES,
};
use high::Channel;
use inverse::{Overlap, Transforms};
use resample::{Position, Resampler};
use std::collections::VecDeque;
use std::f32::consts::SQRT_2;
use std::ops::Range;
use toc::{Layout, Part, Toc};

/// Finds the packets in a file or stream where each one starts with a sync word (`.ac4`).
///
/// What is not a packet, or has a wrong checksum, gives an error. The next packet comes after it.
#[derive(Clone, Debug)]
pub struct Ac4Reader<'a> {
    file: &'a [u8],
}

/// The place of the data, and the whole size.
fn find_data(file: &[u8]) -> Option<(Range<usize>, usize)> {
    let has_checksum = match file {
        [0xac, 0x40, ..] => false,
        [0xac, 0x41, ..] => true,
        _ => return None,
    };
    let (start, size) = match *file.get(2..7)? {
        [0xff, 0xff, a, b, c] => (7, u32::from_be_bytes([0, a, b, c]) as usize),
        [a, b, ..] => (4, usize::from(u16::from_be_bytes([a, b]))),
        _ => return None,
    };
    Some((start..start + size, start + size + if has_checksum { 2 } else { 0 }))
}

impl<'a> Ac4Reader<'a> {
    /// Takes the whole file.
    pub fn new(file: &'a [u8]) -> Self {
        Ac4Reader { file }
    }
}

impl<'a> Iterator for Ac4Reader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        let file = self.file;
        if file.is_empty() {
            return None;
        }
        let mut error = DecodeError::Invalid("there is no AC-4 packet here");
        if let Some((data, size)) = find_data(file) {
            if size > file.len() {
                error = DecodeError::Invalid("an AC-4 packet is cut off");
            } else if size > data.end && crc16(&file[2..size]) != 0 {
                error = DecodeError::Invalid("the checksum of an AC-4 packet is wrong");
            } else {
                self.file = &file[size..];
                return Some(Ok(&file[data]));
            }
        }
        // A packet ends at the start of another one, or at the end.
        let is_packet = |&at: &usize| {
            find_data(&file[at..]).is_some_and(|(_, size)| {
                at + size == file.len()
                    || file.get(at + size..).is_some_and(|rest| find_data(rest).is_some())
            })
        };
        self.file = &file[(1..file.len()).find(is_packet).unwrap_or(file.len())..];
        Some(Err(error))
    }
}

/// An `.ac4` file, or an MP4 file with AC-4.
#[derive(Clone, Debug)]
pub struct Ac4File<'a> {
    packets: Vec<Result<&'a [u8]>>,
    sample_rate: u32,
    speakers: Vec<Speaker>,
}

impl<'a> Ac4File<'a> {
    /// Opens a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let packets = match file.get(4..8) {
            Some(b"ftyp") => mp4::find_packets(file, b"ac-4")?.into_iter().map(Ok).collect(),
            _ => Ac4Reader::new(file).collect::<Vec<_>>(),
        };
        let mut result = Err(DecodeError::Invalid("this is not an AC-4 file"));
        for packet in packets.iter().flatten() {
            result = Toc::read(&mut BitReader::new(packet));
            if result.is_ok() {
                break;
            }
        }
        let toc = result?;
        let parts = toc.choose().map_or(Vec::new(), |(_, parts)| parts);
        let mut speakers: Vec<Speaker> = Vec::new();
        for (_, speaker) in parts.iter().flat_map(|part| speakers_of(part.layout)) {
            if !speakers.contains(&speaker) {
                speakers.push(speaker);
            }
        }
        speakers.sort();
        Ok(Ac4File { packets, sample_rate: toc.sample_rate(), speakers })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers the channels are for at the start.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The packets, for [`Decoder`].
    pub fn packets(&self) -> impl Iterator<Item = Result<&'a [u8]>> + '_ {
        self.packets.iter().cloned()
    }

    /// Decodes the file.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let mut decoder = Decoder::new();
        self.packets().map(move |packet| match packet {
            Ok(packet) => decoder.decode(packet),
            Err(error) => {
                decoder.reset();
                Err(error)
            }
        })
    }
}

/// Where a channel of a layout is, and for which speaker.
fn speakers_of(layout: Layout) -> Vec<(usize, Speaker)> {
    let mut all = all_speakers(layout.mode);
    if !layout.has_back {
        all.retain(|(place, _)| !matches!(*place, H | I));
    }
    if !layout.has_center {
        all.retain(|(place, _)| *place != C);
    }
    // Only two speakers above can be at the sides.
    let (empty, sides): (&[usize], &[usize]) = match layout.tops {
        0 => (&[F, G, J, K], &[]),
        1 => (&[J, K], &[F, G]),
        2 => (&[F, G], &[J, K]),
        _ => return all,
    };
    if layout.mode >= 11 {
        all.retain(|(place, _)| !empty.contains(place));
        for (place, speaker) in &mut all {
            match sides.iter().position(|side| side == place) {
                Some(0) => *speaker = Speaker::TopSideLeft,
                Some(_) => *speaker = Speaker::TopSideRight,
                None => {}
            }
        }
    }
    all
}

/// The same for all channels that a packet can have.
fn all_speakers(mode: u8) -> Vec<(usize, Speaker)> {
    use Speaker::*;
    let front = [(A, FrontLeft), (B, FrontRight), (C, FrontCenter)];
    let sides = [(D, SideLeft), (E, SideRight)];
    let tops = [(F, TopFrontLeft), (G, TopFrontRight)];
    let mut all = match mode {
        0 => return vec![(A, FrontCenter)],
        1 => return front[..2].to_vec(),
        2 => return front.to_vec(),
        3 | 4 => [&front[..], &sides].concat(),
        5 | 6 => [&front[..], &sides, &[(F, BackLeft), (G, BackRight)]].concat(),
        7 | 8 => [&front[..], &sides, &[(F, WideLeft), (G, WideRight)]].concat(),
        9 | 10 => [&front[..], &sides, &tops].concat(),
        _ => {
            let back = [(H, BackLeft), (I, BackRight), (J, TopBackLeft), (K, TopBackRight)];
            [&front[..], &sides, &tops, &back].concat()
        }
    };
    if mode >= 13 {
        all.extend([(L, FrontLeftOfCenter), (M, FrontRightOfCenter)]);
    }
    if mode.is_multiple_of(2) {
        all.push((LOW, LowFrequency));
    }
    all
}

/// The pairs of channels that are made from one, in the order of a packet: their places, and which
/// filters they use.
fn splits(layout: Layout, from_surround: bool) -> &'static [(usize, usize, usize)] {
    match layout.mode {
        0..=2 => &[(A, B, 0)],
        3 | 4 => &[(A, D, 0), (B, E, 1)],
        5 | 6 => &[(D, F, 0), (E, G, 1)],
        7..=10 if from_surround => &[(D, F, 0), (E, G, 1)],
        7..=10 => &[(A, F, 0), (B, G, 1)],
        11 | 12 => &[(D, H, 0), (E, I, 0), (F, J, 1), (G, K, 1)],
        _ => &[(D, H, 0), (E, I, 0), (F, J, 1), (G, K, 1), (A, L, 2), (B, M, 2)],
    }
}

/// The numbers for a frame rate.
struct Rate {
    /// The samples of a packet.
    frame: usize,
    /// How many samples and packets later the parameters are used, so that they fit to the sound.
    samples: usize,
    packets: usize,
}

impl Rate {
    fn new(rate: usize) -> Self {
        let (frame, samples, packets) = match rate {
            0 | 1 => (1920, 288, 1),
            3 | 4 => (1536, 96, 1),
            5 | 6 => (960, 960, 2),
            7 => (1024, 1056, 2),
            8 | 9 => (768, 672, 2),
            10 => (512, 1312, 4),
            11 | 12 => (384, 864, 4),
            _ => (2048, 352, 1),
        };
        Rate { frame, samples, packets }
    }
}

/// The rate number if the sound of a packet has `1 / factor` of its time.
fn faster(rate: usize, factor: usize) -> usize {
    match (rate, factor) {
        (_, 1) => rate,
        (0 | 1, _) => rate + 5,
        (2..=4, 2) => rate + 5,
        (2..=4, _) => rate + 8,
        _ => rate + 3,
    }
}

/// The rate number if the sound is only complete with so many packets.
fn slower(rate: usize, fraction: usize) -> usize {
    match (rate, fraction) {
        (_, 1) => rate,
        (5..=9, _) => rate - 5,
        (_, 2) => rate - 3,
        _ => rate - 8,
    }
}

/// Decodes one part of the packets.
#[derive(Clone, Debug)]
struct PartDecoder {
    layout: Layout,
    from_surround: bool,
    rate: usize,
    parser: Parser,
    controls: VecDeque<Control>,
    transforms: Transforms,
    overlaps: Vec<Overlap>,
    /// Samples that wait for their parameters.
    waiting: Vec<Vec<f32>>,
    bank: Dct4,
    analyses: Vec<Analysis>,
    channels: Vec<Option<Channel>>,
    splitters: Vec<Splitter>,
    spreader: Spreader,
    syntheses: Vec<Synthesis>,
}

impl PartDecoder {
    fn new(part: &Part, rate: usize, is_48: bool) -> Self {
        let Rate { frame, samples, packets: _ } = Rate::new(rate);
        let slots = frame / BANDS;
        let lag = if frame >= 1536 { 6 } else { 3 };
        let mut channels = vec![None; PLACES];
        for (place, _) in speakers_of(part.layout) {
            channels[place] = Some(Channel::new(slots, lag));
        }
        let splits = splits(part.layout, part.from_surround);
        PartDecoder {
            layout: part.layout,
            from_surround: part.from_surround,
            rate,
            parser: Parser::new(part.layout, frame, is_48),
            controls: VecDeque::new(),
            transforms: Transforms::default(),
            overlaps: vec![Overlap::new(frame); PLACES],
            waiting: vec![vec![0.0; samples]; PLACES],
            bank: Dct4::new(BANDS),
            analyses: vec![Analysis::new(); PLACES],
            channels,
            splitters: splits.iter().map(|&(_, _, kind)| Splitter::new(kind)).collect(),
            spreader: Spreader::new(),
            syntheses: vec![Synthesis::new(); PLACES],
        }
    }

    /// Decodes the data of a part. Gives the samples of each speaker.
    fn decode(&mut self, sequence: u32, is_start: bool, data: &[u8]) -> Result<Vec<Vec<f32>>> {
        let mut bits = BitReader::new(data);
        let mut size = bits.size(15)?;
        if bits.flag()? {
            size += toc::long_number(&mut bits, 7)? << 15;
        }
        if size > bits.remaining() / 8 {
            return Err(DecodeError::Invalid("an AC-4 packet is too short"));
        }
        let (tracks, control) = self.parser.read(sequence, is_start, &mut bits)?;
        let Rate { frame, samples: _, packets } = Rate::new(self.rate);
        let places = speakers_of(self.layout);
        let splits = splits(self.layout, self.from_surround);
        let mut sound = vec![Vec::new(); PLACES];
        for &(place, _) in &places {
            let track = tracks.iter().find(|track| track.place == place);
            let (lines, blocks) = match track {
                Some(track) => (&track.lines[..], &track.blocks[..]),
                None => (&[][..], &[][..]),
            };
            let output = &mut sound[place];
            self.overlaps[place].run(lines, blocks, &mut self.transforms, output);
        }
        if matches!(control.coding, Coding::Pairs | Coding::AspxPairs) {
            for &(x, y, _) in splits {
                let (left, right) = sound.split_at_mut(y);
                for (x, y) in left[x].iter_mut().zip(&mut right[0]) {
                    (*x, *y) = (*x + *y, *x - *y);
                }
            }
        }
        self.controls.push_back(control);
        let control = match self.controls.len() > packets {
            true => self.controls.pop_front(),
            false => None,
        };
        for &(place, _) in &places {
            let waiting = &mut self.waiting[place];
            waiting.extend(&sound[place]);
            let Some(channel) = &mut self.channels[place] else { continue };
            let samples = waiting[..frame].chunks_exact(BANDS);
            let slots: Vec<Bands> =
                samples.map(|samples| self.analyses[place].run(samples, &mut self.bank)).collect();
            channel.push(&slots);
            waiting.drain(..frame);
        }
        let width = if frame >= 1536 { 2 } else { 1 };
        let envelopes = control.as_ref().map_or(&[][..], |control| &control.envelopes);
        if let Some(companding) = control.as_ref().and_then(|control| control.companding.as_ref()) {
            high::expand(companding, &mut self.channels, envelopes, width);
        }
        let mut slots: Vec<Vec<Bands>> = vec![Vec::new(); PLACES];
        for (place, channel) in self.channels.iter_mut().enumerate() {
            let Some(channel) = channel else { continue };
            let of_place = envelopes.iter().find(|(other, _)| *other == place);
            slots[place] = channel.run(of_place.map(|(_, envelopes)| envelopes), width);
        }
        let mut gains = [1.0; PLACES];
        match control.as_ref().map(|control| &control.coupling) {
            Some(Coupling::Pairs(pairs)) => {
                let start = control.as_ref().map_or(0, |control| control.start);
                let all = splits.iter().zip(pairs).zip(&mut self.splitters);
                for ((&(x, y, _), pair), splitter) in all {
                    let (left, right) = slots.split_at_mut(y);
                    let values = [&pair.alpha, &pair.beta];
                    splitter.run(&mut left[x], &mut right[0], values, &pair.times, start);
                }
                if self.layout.mode > 1 {
                    gains[D..=G].fill(SQRT_2);
                }
            }
            Some(Coupling::Five(five)) => {
                let output = self.spreader.run(&slots[A], &slots[B], five);
                for (place, output) in [A, D, B, E, C].into_iter().zip(output) {
                    slots[place] = output;
                }
                gains[C..=E].fill(SQRT_2);
            }
            _ => {}
        }
        if self.layout.mode >= 11 {
            gains[A..=C].fill(2.0);
            gains[D..=K].fill(SQRT_2);
            if self.layout.mode >= 13 {
                gains[A..=B].fill(1.0);
            }
        }
        let output = places.iter().map(|&(place, _)| {
            let mut output = Vec::with_capacity(frame);
            for &slot in &slots[place] {
                self.syntheses[place].run(slot, &mut self.bank, &mut output);
            }
            let gain = gains[place] * SCALE;
            output.iter_mut().for_each(|sample| *sample *= gain);
            output
        });
        Ok(output.collect())
    }
}

/// Full scale in the packets.
const SCALE: f32 = 1.0 / 32768.0;

/// Decodes AC-4 packets, without a sync word.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    parts: Vec<Option<PartDecoder>>,
    /// The data of each part from the packets before, if only some packets together are complete.
    pending: Option<Pending>,
    resampler: Option<(usize, Resampler)>,
    positions: Vec<Position>,
}

#[derive(Clone, Debug)]
struct Pending {
    sequence: u32,
    starts: Vec<bool>,
    data: Vec<Vec<u8>>,
}

impl Decoder {
    /// The packets say all that is needed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the packets before. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Decoder { resampler: self.resampler.take(), ..Decoder::default() };
    }

    /// Decodes a packet. The sound comes a bit later than the packets, and not all have the same number of
    /// samples. After an error and at the start, packets give errors until one comes that needs none before.
    /// Sound with more than 30 packets in a second can be in two or four packets together. Then, only the
    /// last of them gives samples.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let result = self.decode_packet(packet);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn decode_packet(&mut self, packet: &[u8]) -> Result<Frame> {
        let toc = Toc::read(&mut BitReader::new(packet))?;
        let rate = toc.sample_rate();
        let Some((presentation, parts)) = toc.choose() else {
            return Ok(Frame::new(rate, &[], Vec::new()));
        };
        // The data of each part, for each time of a packet
        let data = |part: &Part, time: usize| -> Result<&[u8]> {
            // Some real streams name a part that is one after the last, for silence.
            let index = (part.index.unwrap_or(0) + time).min(toc.sizes.len() - 1);
            let before = toc.sizes.get(..index).ok_or(MISSING)?;
            let start = before.iter().fold(toc.start, |sum, &size| sum.saturating_add(size));
            let size = *toc.sizes.get(index).ok_or(MISSING)?;
            let rest = packet.get(start..).ok_or(MISSING)?;
            match size {
                usize::MAX => Ok(rest),
                _ => rest.get(..size).ok_or(MISSING),
            }
        };
        let (factor, fraction) = (presentation.factor, presentation.fraction);
        let mut sound: Vec<(Speaker, Vec<f32>)> = Vec::new();
        self.parts.resize_with(parts.len(), || None);
        if fraction > 1 {
            let place = toc.sequence as usize % fraction;
            if place == 0 {
                self.pending = Some(Pending {
                    sequence: toc.sequence,
                    starts: parts.iter().map(|part| part.starts[0]).collect(),
                    data: vec![Vec::new(); parts.len()],
                });
            }
            let pending = self.pending.as_mut();
            let fits = |pending: &&mut Pending| {
                pending.sequence as usize + place == toc.sequence as usize
                    && pending.data.len() == parts.len()
            };
            let pending = pending.filter(fits).ok_or(MISSING)?;
            for (all, part) in pending.data.iter_mut().zip(&parts) {
                all.extend(data(part, 0)?);
            }
            if place + 1 < fraction {
                return Ok(Frame::new(rate, &[], Vec::new()));
            }
        }
        let pending = self.pending.take();
        let rate_number = slower(faster(toc.rate, factor), fraction);
        for (i, (part, decoder)) in parts.iter().zip(&mut self.parts).enumerate() {
            let is_same = decoder.as_ref().is_some_and(|decoder| {
                (decoder.layout, decoder.from_surround, decoder.rate)
                    == (part.layout, part.from_surround, rate_number)
            });
            if !is_same {
                *decoder = None;
            }
            let decoder =
                decoder.get_or_insert_with(|| PartDecoder::new(part, rate_number, toc.is_48));
            for time in 0..factor {
                let channels = match &pending {
                    Some(pending) => {
                        decoder.decode(pending.sequence, pending.starts[i], &pending.data[i])?
                    }
                    None => decoder.decode(toc.sequence, part.starts[time], data(part, time)?)?,
                };
                let before = time * Rate::new(rate_number).frame;
                for ((_, speaker), samples) in speakers_of(part.layout).into_iter().zip(channels) {
                    let found = sound.iter().position(|(other, _)| *other == speaker);
                    let found = found.unwrap_or_else(|| {
                        sound.push((speaker, Vec::new()));
                        sound.len() - 1
                    });
                    let to = &mut sound[found].1;
                    to.resize(before + samples.len(), 0.0);
                    to[before..].iter_mut().zip(samples).for_each(|(to, sample)| *to += sample);
                }
            }
        }
        let (speakers, mut channels): (Vec<_>, Vec<_>) = sound.into_iter().unzip();
        let ratio = match toc.rate {
            0 | 3 | 5 | 8 | 11 => (1001, 960),
            1 | 4 | 6 | 9 | 12 => (25, 24),
            2 | 7 | 10 => (15, 16),
            _ => (1, 1),
        };
        if ratio != (1, 1) && toc.is_48 {
            if self.resampler.as_ref().is_none_or(|(up, _)| *up != ratio.0) {
                self.resampler = Some((ratio.0, Resampler::new(ratio.0, ratio.1)));
                self.positions.clear();
            }
            if let Some((_, resampler)) = &self.resampler {
                // New channels start at the same place as the others.
                let place = self.positions.first().cloned();
                let new = || place.as_ref().map_or_else(Position::new, Position::silent);
                self.positions.resize_with(channels.len(), new);
                for (samples, position) in channels.iter_mut().zip(&mut self.positions) {
                    *samples = resampler.run(samples, position);
                }
            }
        }
        Ok(Frame::new(rate, &speakers, channels))
    }
}

const MISSING: DecodeError = DecodeError::Invalid("an AC-4 packet has data that is missing");
