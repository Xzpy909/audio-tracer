//! DTS, also known as DTS Coherent Acoustics or DTS Digital Surround.
//!
//! [`DtsReader`] finds the packets of `.dts` and `.dtshd` files, and of DTS that is stored as the
//! samples of a WAV file or an audio CD. For Matroska and MP4 they come from a demuxer. The decoder
//! needs no settings.
//!
//! DTS-HD mostly has a normal DTS frame in each packet and more data after it. If that data is
//! lossless (DTS-HD Master Audio), this decodes it. Other data can have more channels, twice the sample
//! rate, or more detail, and is decoded too. Only DTS Express is not supported.
//!
//! DTS:X is DTS-HD with more in the lossless part: mostly four height channels. The decoder gives
//! them if [`Decoder::set_heights`] is on.
//!
//! ```no_run
//! use audio_tracer::dts::{Decoder, DtsReader};
//!
//! let file = std::fs::read("moonforge.dts")?;
//! let mut decoder = Decoder::new();
//! for packet in DtsReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod codebooks;
mod core;
mod exact;
mod extension;
mod filter;
mod header;
mod lossless;
mod more;
mod number;
mod tables;

use self::core::{read_bands, Kind, Last};
use self::exact::ExactFilter;
use self::extension::{extension_size, find_sound};
use self::filter::{Filter, FloatFilter, LowHistory, BANDS};
use self::header::{Header, Packing, EXTENSION_SYNC, SHORTEST};
use self::lossless::Buffer;
use self::more::{
    add_detail, find_inside, read_channels_start, read_wide, MoreChannels, Parts, WIDE_BANDS,
};
use self::number::Number;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use std::borrow::Cow;

/// Decodes the packets of a stream, one after the other.
#[derive(Clone, Debug)]
pub struct Decoder {
    normal: Core<FloatFilter>,
    /// The same for lossless streams, if this is one.
    exact: Option<Core<ExactFilter>>,
    buffer: Buffer,
    with_heights: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

const NO_FRAME: DecodeError = DecodeError::Invalid("a DTS packet has no frame");
const CUT_OFF: DecodeError = DecodeError::Invalid("a DTS frame is cut off");

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder {
            normal: Core::new(FloatFilter::new()),
            exact: None,
            buffer: Buffer::default(),
            with_heights: false,
        }
    }

    /// Sets whether to give the four height channels of DTS:X on their own. At the start it is off.
    ///
    /// They are also in the front and back channels, for devices without speakers above. If this is
    /// on, they are taken out of those. It changes nothing for other streams, and for DTS:X with
    /// objects, which is not supported. That has all sounds in the normal channels.
    pub fn set_heights(&mut self, with_heights: bool) {
        self.with_heights = with_heights;
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.normal.reset();
        self.exact = None;
        self.buffer = Buffer::default();
    }

    /// Decodes a packet. It mostly gives 512 samples for each channel.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let packing = Packing::find(packet);
        let data = packing.map_or(Cow::Borrowed(packet), |packing| packing.unpack(packet));
        let mut frame = None;
        let mut rest = &data[..];
        if packing.is_some() {
            let mut bits = BitReader::new(&data);
            let header = Header::read(&mut bits)?;
            let start = bits.position();
            rest = data.get(header.size.next_multiple_of(4)..).unwrap_or(&[]);
            let data = data.get(..header.size).ok_or(CUT_OFF)?;
            frame = Some((header, data, start));
        } else if !rest.starts_with(&EXTENSION_SYNC) {
            return Err(NO_FRAME);
        }

        let sound = find_sound(rest);
        let parts = sound.as_ref().map_or(Parts::default(), |sound| sound.parts);
        let lossless = sound.map(|sound| sound.lossless);
        if frame.is_none() {
            let lossless =
                lossless?.ok_or(DecodeError::Unsupported("DTS-HD without a normal frame"))?;
            return Ok(lossless::decode(
                &self.buffer.next(&lossless)?,
                lossless.has_speakers,
                self.with_heights,
                None,
            )?
            .into());
        }
        let (header, data, start) = frame.ok_or(NO_FRAME)?;
        // If the lossless part is damaged, there is still the normal frame. The steps with 128
        // samples for each low frequency sample are only known for floating point.
        let lossless = lossless.ok().flatten();
        let is_exact = lossless.is_some() || self.exact.is_some();
        if !is_exact || header.low_frequency == Some(128) {
            let (speakers, mut samples) = self.normal.decode(&header, data, start, Some(&parts))?;
            remove_center(&header, &speakers, &mut samples);
            let is_wide = self.normal.is_wide;
            let sample_rate = header.sample_rate * if is_wide { 2 } else { 1 };
            return Ok(Frame::new(sample_rate, &speakers, samples));
        }
        let exact = self.exact.get_or_insert_with(|| Core::new(ExactFilter::new()));
        let lossless = lossless
            .and_then(|part| Some((self.buffer.next(&part).ok()?, part.has_speakers)))
            .and_then(|(data, has_speakers)| {
                let rate = lossless::core_rate(&data, has_speakers).ok()?;
                Some((data, has_speakers, rate))
            });
        if let Some((_, _, rate)) = lossless {
            let is_wide = rate == 2 * header.sample_rate;
            if is_wide != exact.filter.is_wide {
                exact.reset();
                exact.filter.is_wide = is_wide;
            }
        }
        let (speakers, samples) = exact.decode(&header, data, start, None)?;
        let mut core = lossless::Output {
            sample_rate: header.sample_rate * if exact.filter.is_wide { 2 } else { 1 },
            speakers,
            samples,
        };
        let output = lossless.and_then(|(data, has_speakers, _)| {
            lossless::decode(&data, has_speakers, self.with_heights, Some(&core)).ok()
        });
        if output.is_none() {
            remove_center(&header, &core.speakers, &mut core.samples);
        }
        Ok(output.unwrap_or(core).into())
    }
}

impl From<lossless::Output> for Frame {
    fn from(output: lossless::Output) -> Self {
        Frame::from_whole(output.sample_rate, &output.speakers, &output.samples, 24)
    }
}

/// Decodes the normal frames.
#[derive(Clone, Debug)]
struct Core<F: Filter> {
    filter: F,
    /// Whether the last frame had twice the sample rate.
    is_wide: bool,
    channels: Vec<(Last<F::Sample>, F::History)>,
    /// The same as in the channels for what each one has in addition at that rate.
    wide: Vec<Last<F::Sample, WIDE_BANDS>>,
    low: LowHistory<F::Sample>,
}

impl<F: Filter> Core<F> {
    fn new(filter: F) -> Self {
        Core {
            filter,
            is_wide: false,
            channels: Vec::new(),
            wide: Vec::new(),
            low: LowHistory::default(),
        }
    }

    fn reset(&mut self) {
        self.channels.clear();
        self.wide.clear();
        self.low = LowHistory::default();
    }

    /// Decodes a frame. Its header has as many bits as `start` says. If there are no parts, not even
    /// empty ones, what DTS-HD has in the frame is left out too.
    #[allow(clippy::type_complexity)]
    fn decode(
        &mut self,
        header: &Header,
        data: &[u8],
        start: usize,
        parts: Option<&Parts>,
    ) -> Result<(Vec<Speaker>, Vec<Vec<F::Sample>>)> {
        let mut speakers = header.speakers()?.to_vec();
        // The back center is an extension that ends at the end of the frame.
        let has_center = header.has_back_center && speakers.contains(&Speaker::SideLeft);
        let extension = if has_center { find_back_center(data) } else { None };
        let count = speakers.len();
        // Without them, there are still the other channels.
        let inside = || find_inside(data, false).filter(|_| header.has_more_channels);
        let more = parts.and_then(|parts| parts.channels.or_else(inside));
        let more = more.and_then(|data| read_channels_start(data).ok());
        let more = more.filter(|(more, ..)| {
            extension.is_none() && more.speakers.iter().all(|speaker| !speakers.contains(speaker))
        });
        let new = more.as_ref().map_or(0, |(more, ..)| more.speakers.len());
        let all = count + usize::from(extension.is_some()) + new;
        self.channels.resize_with(all, Default::default);

        let mut bits = BitReader::new(data);
        bits.skip(start)?;
        let mut last: Vec<_> = self.channels.iter().map(|channel| channel.0).collect();
        let mut main = read_bands(header, &mut bits, Kind::Main, &mut last[..count])?;
        if let Some(mut bits) = extension {
            // Without it, there are still the other channels.
            match read_bands(header, &mut bits, Kind::BackCenter(&main), &mut last[count..]) {
                Ok(center) => {
                    main.extend(center);
                    speakers.push(Speaker::BackCenter);
                }
                Err(_) => self.channels.truncate(count),
            }
        }
        let mut mix = None;
        if let Some((more, mut bits, end)) = more {
            let kind = Kind::More(&main, end);
            match read_bands(header, &mut bits, kind, &mut last[count..]) {
                Ok(channels) => {
                    main.extend(channels);
                    speakers.extend(&more.speakers);
                    mix = Some(more);
                }
                Err(_) => self.channels.truncate(count),
            }
        }
        let mut wide = None;
        if let Some(parts) = parts {
            if let Some(data) = parts.detail {
                // What is there up to the damage is still better than nothing
                let _ = add_detail(data, &mut main);
            }
            let inside = find_inside(data, true).filter(|_| header.is_wide);
            if let Some(part) = inside.or(parts.wide) {
                let is_inside = inside.is_some();
                self.wide
                    .resize_with(if is_inside { count } else { speakers.len() }, Last::default);
                wide = read_wide(header, part, is_inside, &main, &mut self.wide).ok();
            }
            // If this is damaged, the sample rate stays the same. Only the high sounds are missing
            let is_wide = header.is_wide || parts.wide.is_some();
            if is_wide != self.is_wide {
                self.is_wide = is_wide;
                self.filter.set_wide(is_wide);
                self.channels.iter_mut().for_each(|channel| channel.1 = F::History::default());
            }
            if wide.is_none() {
                self.wide.clear();
            }
        }
        let mut bands = main.bands;
        for (channel, last) in self.channels.iter_mut().zip(last) {
            channel.0 = last;
        }

        let left = speakers.iter().position(|&speaker| speaker == Speaker::FrontLeft);
        let side = speakers.iter().position(|&speaker| speaker == Speaker::SideLeft);
        for left in [left.filter(|_| header.front_sum), side.filter(|_| header.surround_sum)] {
            let Some(left) = left else { continue };
            let (first, second) = bands.split_at_mut(left + 1);
            let (left, right) = (&mut first[left], &mut second[0]);
            for (a, b) in left.iter_mut().flatten().zip(right.iter_mut().flatten()) {
                (*a, *b) = a.sum_and_difference(*b);
            }
        }

        let size = self.filter.size() * header.band_samples;
        let mut output = Vec::with_capacity(speakers.len() + 1);
        for (channel, ((_, history), bands)) in self.channels.iter_mut().zip(&bands).enumerate() {
            let wide = wide.as_ref().and_then(|wide| wide.get(channel));
            let mut samples = Vec::with_capacity(size);
            for i in 0..header.band_samples {
                let mut all = [F::Sample::default(); WIDE_BANDS];
                all.iter_mut().zip(bands).for_each(|(to, band)| *to = band[i]);
                if let Some(wide) = wide {
                    all.iter_mut().zip(wide).for_each(|(to, band)| *to = to.plus(band[i]));
                }
                let used = if self.is_wide { WIDE_BANDS } else { BANDS };
                self.filter.join_bands(history, header.is_exact, &all[..used], &mut samples);
            }
            output.push(samples);
        }
        if let Some(step) = header.low_frequency {
            let mut samples = Vec::with_capacity(size);
            for sample in main.low {
                self.filter.stretch_low(&mut self.low, sample, step, &mut samples);
            }
            samples.resize(size, F::Sample::default());
            speakers.push(Speaker::LowFrequency);
            output.push(samples);
        }
        if let Some(mix) = mix {
            remove_channels(&mix, &speakers, &mut output);
        }
        Ok((speakers, output))
    }
}

/// Removes the back center from the surround channels, if it is in them too. The lossless part needs
/// them as they are, and has its own way to do this.
fn remove_center<N: Number>(header: &Header, speakers: &[Speaker], samples: &mut [Vec<N>]) {
    let find = |wanted| speakers.iter().position(|&speaker| speaker == wanted);
    let Some(center) = find(Speaker::BackCenter).filter(|_| header.is_center_mixed) else { return };
    for side in [Speaker::SideLeft, Speaker::SideRight].into_iter().filter_map(find) {
        for i in 0..samples[side].len() {
            samples[side][i] = samples[side][i].without(samples[center][i]);
        }
    }
}

/// Removes the channels of DTS-HD from the others, if they are mixed into them.
fn remove_channels<N: Number>(mix: &MoreChannels, speakers: &[Speaker], samples: &mut [Vec<N>]) {
    let Some(scale) = mix.scale else { return };
    for (i, speaker) in speakers.iter().enumerate() {
        if mix.speakers.contains(speaker) {
            continue;
        }
        let mut output = std::mem::take(&mut samples[i]);
        for (factors, other) in mix.factors.iter().zip(&mix.speakers) {
            let Some(from) = speakers.iter().position(|speaker| speaker == other) else { continue };
            for (_, factor) in factors.iter().filter(|factor| factor.0 == *speaker) {
                for (sample, from) in output.iter_mut().zip(&samples[from]) {
                    *sample = sample.plus(from.times(-factor));
                }
            }
        }
        samples[i] = output.iter().map(|sample| sample.times(scale)).collect();
    }
}

/// Finds the back center channel in a frame. The bits are at its settings.
fn find_back_center(frame: &[u8]) -> Option<BitReader<'_>> {
    const SYNC: [u8; 4] = [0x5a; 4];
    let starts = (0..frame.len() / 4).map(|i| 4 * i).rev();
    starts.filter(|&start| frame[start..].starts_with(&SYNC)).find_map(|start| {
        let mut bits = BitReader::new(&frame[start..]);
        bits.skip(32).ok()?;
        let size = bits.size(10).ok()? + 1;
        // Some encoders count one byte too much. The other number is for a single channel.
        let is_right = (0..=1).contains(&size.checked_sub(frame.len() - start)?);
        (is_right && bits.bits(7).ok()? == 8).then_some(bits)
    })
}

/// Gives the packets of a `.dts` file in memory. A packet has a frame and its extensions.
///
/// Damaged parts give an error, and then it goes on with the next packet.
#[derive(Clone, Debug)]
pub struct DtsReader<'a> {
    file: &'a [u8],
}

impl<'a> DtsReader<'a> {
    /// Reads a file from its start.
    pub fn new(file: &'a [u8]) -> Self {
        // A .dtshd file has chunks with a name of 8 bytes and a size.
        let mut chunks = if file.starts_with(b"DTSHDHDR") { file } else { &[] };
        while let Some((start, rest)) = chunks.split_first_chunk::<16>() {
            let (name, size) = start.split_at(8);
            let size = size.iter().fold(0, |size, &byte| size << 8 | u64::from(byte));
            let size = usize::try_from(size).unwrap_or(usize::MAX).min(rest.len());
            if name == b"STRMDATA" {
                return DtsReader { file: &rest[..size] };
            }
            chunks = &rest[size..];
        }
        DtsReader { file }
    }
}

impl<'a> Iterator for DtsReader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // In WAV files there is often silence between the frames.
        while let [0, rest @ ..] = self.file {
            self.file = rest;
        }
        let error = match read_size(self.file) {
            _ if self.file.len() < SHORTEST => return None,
            Ok(size) if size <= self.file.len() => {
                let (packet, rest) = self.file.split_at(size);
                self.file = rest;
                return Some(Ok(packet));
            }
            Ok(_) => CUT_OFF,
            Err(error) => error,
        };
        // Go on with the next place that looks like a frame.
        let is_start = |i: &usize| {
            let rest = &self.file[*i..];
            Packing::find(rest).is_some() || rest.starts_with(&EXTENSION_SYNC)
        };
        let next = (1..self.file.len()).find(is_start).unwrap_or(self.file.len());
        self.file = &self.file[next..];
        Some(Err(error))
    }
}

/// The size of the packet at the start of the data.
fn read_size(data: &[u8]) -> Result<usize> {
    let mut size = 0;
    if let Some(packing) = Packing::find(data) {
        let start = packing.unpack(&data[..data.len().min(2 * SHORTEST)]);
        size = packing.packed_size(Header::read(&mut BitReader::new(&start))?.size);
        // Extensions start at a multiple of 4 bytes.
        let next = size.next_multiple_of(4);
        if data.get(next..).is_some_and(|rest| rest.starts_with(&EXTENSION_SYNC)) {
            size = next;
        }
    }
    // Extensions have the numbers 0 to 3. A lower one belongs to the next packet.
    let mut next = 0;
    while let Some(rest) = data.get(size..).filter(|rest| rest.starts_with(&EXTENSION_SYNC)) {
        let number = rest.get(5).map_or(0, |byte| byte >> 6);
        if number < next {
            break;
        }
        next = number + 1;
        size += extension_size(rest)?;
    }
    if size == 0 {
        return Err(NO_FRAME);
    }
    Ok(size)
}
