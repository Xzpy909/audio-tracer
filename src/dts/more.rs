//! What DTS-HD adds to a normal frame: more exact samples (XBR), more channels (XXCH) and twice the
//! sample rate (X96).

use super::codebooks::{BOOKS_17, BOOKS_33};
use super::core::{
    predict, read_block, read_code, read_samples, read_scale, Bands, Channel, Last, Main, DAMAGED,
    HIGH_BANDS,
};
use super::filter::BANDS;
use super::header::Header;
use super::lossless::{find_speakers, loudness};
use super::number::Number;
use super::tables::*;
use crate::bits::BitReader;
use crate::error::Result;
use crate::frame::Speaker;

/// The first bytes of each part.
const DETAIL_SYNC: u32 = 0x655e_315e;
const WIDE_SYNC: u32 = 0x1d95_f262;
const CHANNELS_SYNC: u32 = 0x4700_4a03;

/// What is in the extensions after a frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Parts<'a> {
    pub detail: Option<&'a [u8]>,
    pub channels: Option<&'a [u8]>,
    pub wide: Option<&'a [u8]>,
}

/// Reads the start of a part, and gives the size of its header.
fn start(bits: &mut BitReader, sync: u32) -> Result<usize> {
    if bits.bits(32)? != sync {
        return Err(DAMAGED);
    }
    Ok(bits.size(6)? + 1)
}

/// Goes on with a place that is counted in bytes.
fn go_to(bits: &mut BitReader, byte: usize) -> Result<()> {
    bits.skip((8 * byte).checked_sub(bits.position()).ok_or(DAMAGED)?)
}

/// Finds a part that is inside a normal frame. They go up to its end.
pub(super) fn find_inside(frame: &[u8], is_wide: bool) -> Option<&[u8]> {
    let sync = if is_wide { WIDE_SYNC } else { CHANNELS_SYNC };
    let starts = (0..frame.len() / 4).map(|i| 4 * i).rev();
    starts.map(|start| &frame[start..]).find(|part| {
        part.starts_with(&sync.to_be_bytes())
            && (!is_wide || {
                let size = usize::from(part[4]) << 4 | usize::from(part.get(5).unwrap_or(&0) >> 4);
                size + 1 == part.len()
            })
    })
}

/// Adds more exact values to the samples of the bands.
pub(super) fn add_detail<N: Number>(data: &[u8], main: &mut Main<N>) -> Result<()> {
    let mut bits = BitReader::new(data);
    let header_size = start(&mut bits, DETAIL_SYNC)?;
    let sets = bits.size(2)? + 1;
    let mut sizes = Vec::new();
    for _ in 0..sets {
        sizes.push(bits.size(14)? + 1);
    }
    let has_changes = bits.flag()?;
    let mut counts = Vec::new();
    for _ in 0..sets {
        let channels = bits.size(3)? + 1;
        let size = bits.bits(2)? + 5;
        let mut set = Vec::new();
        for _ in 0..channels {
            set.push(bits.size(size)? + 1);
        }
        if set.iter().any(|&count| count > BANDS) {
            return Err(DAMAGED);
        }
        counts.push(set);
    }
    let mut position = header_size;
    let mut first = 0;
    for (counts, size) in counts.iter().zip(sizes) {
        let part = data.get(position..position + size).ok_or(DAMAGED)?;
        if first + counts.len() > main.bands.len() {
            break;
        }
        add_set(part, main, first, counts, has_changes)?;
        position += size;
        first += counts.len();
    }
    Ok(())
}

fn add_set<N: Number>(
    data: &[u8],
    main: &mut Main<N>,
    first: usize,
    counts: &[usize],
    has_changes: bool,
) -> Result<()> {
    let mut bits = BitReader::new(data);
    let mut start = 0;
    for part in 0..main.parts.len() {
        let (groups, end) = main.parts[part];
        let mut level_sizes = Vec::new();
        for _ in counts {
            level_sizes.push(bits.bits(2)? + 2);
        }
        let mut levels = vec![[0; BANDS]; counts.len()];
        for ((levels, &count), size) in levels.iter_mut().zip(counts).zip(level_sizes) {
            for level in &mut levels[..count] {
                *level = bits.size(size)?;
                if *level >= FINE_STEPS.len() {
                    return Err(DAMAGED);
                }
            }
        }
        let mut scale_sizes = Vec::new();
        for _ in counts {
            scale_sizes.push(bits.bits(3)?);
        }
        let mut scales = vec![[[0; 2]; BANDS]; counts.len()];
        for (i, scales) in scales.iter_mut().enumerate() {
            if scale_sizes[i] == 0 {
                return Err(DAMAGED);
            }
            let is_fine = main.has_fine_scales[first + i];
            let table: &[u32] = if is_fine { &FINE_SCALES } else { &ROUGH_SCALES };
            for (band, scales) in scales.iter_mut().enumerate().take(counts[i]) {
                if levels[i][band] > 0 {
                    let is_changed = has_changes && main.changes[part][first + i][band] > 0;
                    for scale in &mut scales[..1 + usize::from(is_changed)] {
                        *scale = *table.get(bits.size(scale_sizes[i])?).ok_or(DAMAGED)?;
                    }
                }
            }
        }
        for group in 0..groups {
            for (i, &count) in counts.iter().enumerate() {
                for band in 0..count {
                    let level = levels[i][band];
                    if level == 0 {
                        continue;
                    }
                    let mut samples = [0; 8];
                    read_block(&mut bits, level, &mut samples)?;
                    let change = main.changes[part][first + i][band];
                    let is_changed = has_changes && change > 0 && group >= change;
                    let scale = scales[i][band][usize::from(is_changed)];
                    let scale = N::scale(FINE_STEPS[level], 1 << 22, scale);
                    let output = main.bands[first + i][band][start..end].iter_mut();
                    for (output, sample) in output.skip(8 * group).zip(samples) {
                        *output = output.plus(N::scaled(sample, scale));
                    }
                }
            }
            if (main.has_more_words || group == groups - 1) && bits.bits(16)? != 0xffff {
                return Err(DAMAGED);
            }
        }
        start = end;
    }
    Ok(())
}

/// Channels in addition to the usual ones.
#[derive(Clone, Debug)]
pub(super) struct MoreChannels {
    pub speakers: Vec<Speaker>,
    /// What the channels before have to be multiplied with, if these are mixed into them.
    pub scale: Option<f64>,
    /// For each channel: how much of it is in the other ones.
    pub factors: Vec<Vec<(Speaker, f64)>>,
}

/// Reads the start of a part with more channels. The bits are at the settings of these channels
/// afterwards, and the last value says in which bit those end.
pub(super) fn read_channels_start(data: &[u8]) -> Result<(MoreChannels, BitReader<'_>, usize)> {
    let mut bits = BitReader::new(data);
    let header_size = start(&mut bits, CHANNELS_SYNC)?;
    bits.skip(1)?;
    let mask_size = bits.bits(5)? + 1;
    // Only one set of channels was ever used
    if mask_size < 7 || bits.bits(2)? != 0 {
        return Err(DAMAGED);
    }
    bits.skip(14)?;
    go_to(&mut bits, header_size)?;
    let end = 8 * (header_size + bits.size(7)? + 1);
    let count = bits.size(3)? + 1;
    let speakers = find_speakers(bits.bits(mask_size - 6)? << 6);
    if speakers.len() != count {
        return Err(DAMAGED);
    }
    let mut more = MoreChannels { speakers, scale: None, factors: vec![Vec::new(); count] };
    if bits.flag()? {
        let is_mixed = bits.flag()?;
        let quiet = loudness(code(bits.bits(6)?))?.ok_or(DAMAGED)?;
        more.scale = is_mixed.then_some(1.0 / quiet);
        let mut masks = Vec::new();
        for _ in 0..count {
            masks.push(find_speakers(bits.bits(mask_size)?));
        }
        for (factors, speakers) in more.factors.iter_mut().zip(masks) {
            for speaker in speakers {
                let sign = if bits.flag()? { 1.0 } else { -1.0 };
                let loudness = loudness(code(bits.bits(6)?))?.unwrap_or(0.0);
                factors.push((speaker, sign * loudness));
            }
        }
    }
    Ok((more, bits, end))
}

/// The codes here have only every fourth step.
fn code(number: u32) -> u32 {
    (4 * number).saturating_sub(3)
}

/// How many bands there are with twice the sample rate.
pub(super) const WIDE_BANDS: usize = 2 * BANDS;

/// The settings of the channels for twice the sample rate.
struct Wide {
    is_fine: bool,
    /// The first band that has more here.
    first: usize,
    channels: Vec<Channel>,
}

/// Reads what the bands have in addition at twice the sample rate. `last` has a value for each channel.
pub(super) fn read_wide<N: Number>(
    header: &Header,
    data: &[u8],
    is_inside: bool,
    main: &Main<N>,
    last: &mut [Last<N, WIDE_BANDS>],
) -> Result<Vec<Bands<N>>> {
    let samples = header.band_samples;
    let mut output = vec![vec![vec![N::default(); samples]; WIDE_BANDS]; last.len()];
    let mut bits = BitReader::new(data);
    let mut first = 0;
    if is_inside {
        if bits.bits(32)? != WIDE_SYNC {
            return Err(DAMAGED);
        }
        bits.skip(12)?;
        let version = bits.bits(4)?;
        let count = main.counts.len();
        let has_checks = header.has_checks;
        let wide = read_wide_settings(&mut bits, version, count)?;
        if has_checks {
            bits.skip(16)?;
        }
        read_wide_set(header, bits, &wide, has_checks, main, last, &mut output)?;
        return Ok(output);
    }
    let header_size = start(&mut bits, WIDE_SYNC)?;
    let version = bits.bits(4)?;
    // Check words for the settings
    bits.skip(1)?;
    let sets = bits.size(2)? + 1;
    let mut sizes = Vec::new();
    for _ in 0..sets {
        sizes.push(bits.size(12)? + 1);
    }
    let mut counts = Vec::new();
    for _ in 0..sets {
        counts.push(bits.size(3)? + 1);
    }
    let mut position = header_size;
    for (size, count) in sizes.into_iter().zip(counts) {
        let part = data.get(position..position + size).ok_or(DAMAGED)?;
        position += size;
        let all = first..first + count;
        let Some(last) = last.get_mut(all.clone()) else { break };
        let mut bits = BitReader::new(part);
        let end = bits.size(7)? + 1;
        let mut wide = read_wide_settings(&mut bits, version, count)?;
        if first > 0 {
            count_joint(&mut wide.channels)?;
        }
        go_to(&mut bits, end)?;
        read_wide_set(header, bits, &wide, false, main, last, &mut output[all])?;
        first += count;
    }
    Ok(output)
}

/// In the sets after the first one, the numbers for other channels start one channel before the set.
pub(super) fn count_joint(channels: &mut [Channel]) -> Result<()> {
    for channel in channels.iter_mut().filter(|channel| channel.joint > 0) {
        channel.joint -= 1;
        // No encoder takes bands from that other set
        if channel.joint == 0 {
            return Err(DAMAGED);
        }
    }
    Ok(())
}

fn read_wide_settings(bits: &mut BitReader, version: u32, count: usize) -> Result<Wide> {
    let is_fine = bits.flag()?;
    let first = if version < 8 { bits.size(5)? } else { BANDS };
    let mut channels = vec![Channel { factors: [1 << 22; 10], ..Channel::default() }; count];
    for channel in &mut channels {
        channel.bands = bits.size(6)? + 1;
    }
    for channel in &mut channels {
        channel.joint = bits.size(3)?;
    }
    for channel in &mut channels {
        channel.scale_book = bits.size(3)?;
    }
    for channel in &mut channels {
        channel.level_book = bits.size(3)?;
    }
    let is_valid = |channel: &Channel| {
        channel.bands >= BANDS && channel.joint <= count && channel.scale_book < 7
    };
    if first > 27 && version < 8 || !channels.iter().all(is_valid) {
        return Err(DAMAGED);
    }
    for (level, size) in [1, 2, 2, 2, 2, 3, 3, 3, 3, 3].into_iter().enumerate() {
        for channel in &mut channels {
            let is_read = level < if is_fine { 10 } else { 6 };
            // The last number is for samples without a code book
            channel.books[level] = if is_read { bits.size(size)? } else { 7 };
        }
    }
    Ok(Wide { is_fine, first, channels })
}

/// The settings of a band for a part of the frame.
#[derive(Clone, Copy, Default)]
struct Band {
    predictor: Option<usize>,
    level: usize,
    scale: u32,
}

fn read_wide_set<N: Number>(
    header: &Header,
    mut bits: BitReader,
    wide: &Wide,
    has_checks: bool,
    main: &Main<N>,
    last: &mut [Last<N, WIDE_BANDS>],
    output: &mut [Bands<N>],
) -> Result<()> {
    let bits = &mut bits;
    let mut start = 0;
    for &(groups, end) in &main.parts {
        let mut bands = vec![[Band::default(); WIDE_BANDS]; wide.channels.len()];
        let joint_scales = read_wide_bands(bits, wide, &mut bands)?;
        if has_checks {
            bits.skip(16)?;
        }
        for (i, channel) in wide.channels.iter().enumerate() {
            for band in wide.first..channel.bands {
                let Band { level, scale, .. } = bands[i][band];
                let output = &mut output[i][band][start..end];
                match level {
                    0 if scale > 1 => {
                        // Only the loudness is stored. These are some random numbers
                        for sample in output {
                            *sample = N::from_high(super::core::noise(&mut last[i].1), scale);
                        }
                    }
                    1 => {
                        for output in output.chunks_mut(16).take(groups.div_ceil(2)) {
                            let samples = &HIGH_BANDS[32 * bits.size(10)?..];
                            for (output, &sample) in output.iter_mut().zip(samples) {
                                *output = N::from_high(sample as i8, scale);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for group in 0..groups {
            for (i, channel) in wide.channels.iter().enumerate() {
                for band in wide.first..channel.bands {
                    let Band { level, scale, .. } = bands[i][band];
                    if level < 2 {
                        continue;
                    }
                    let level = level - 1;
                    let mut samples = [0; 8];
                    let factor = read_samples(bits, channel, level, &mut samples)?;
                    let steps = if header.is_fine { &FINE_STEPS } else { &STEPS };
                    let scale = N::scale(steps[level], factor, scale);
                    let output = output[i][band][start..end].iter_mut().skip(8 * group);
                    for (output, sample) in output.zip(samples) {
                        *output = N::scaled(sample, scale);
                    }
                }
            }
            if (header.has_more_words || group == groups - 1) && bits.bits(16)? != 0xffff {
                return Err(DAMAGED);
            }
        }
        for (last, (bands, output)) in last.iter().zip(bands.iter().zip(&mut *output)) {
            for ((band, last), samples) in bands.iter().zip(&last.0).zip(output) {
                if let Some(predictor) = band.predictor {
                    predict(&mut samples[start..end], last, predictor);
                }
            }
        }
        for (i, (channel, scales)) in wide.channels.iter().zip(joint_scales).enumerate() {
            for (band, scale) in (channel.bands..).zip(scales) {
                for sample in start..end {
                    output[i][band][sample] = output[channel.joint - 1][band][sample].joined(scale);
                }
            }
        }
        for (last, output) in last.iter_mut().zip(&*output) {
            last.update(output, start, end);
        }
        start = end;
    }
    Ok(())
}

/// Reads the settings of all bands. The result is how loud the bands are that come from another channel.
fn read_wide_bands(
    bits: &mut BitReader,
    wide: &Wide,
    bands: &mut [[Band; WIDE_BANDS]],
) -> Result<Vec<Vec<i32>>> {
    let channels = &wide.channels;
    let mut is_predicted = vec![[false; WIDE_BANDS]; channels.len()];
    for (channel, is_predicted) in channels.iter().zip(&mut is_predicted) {
        for is_predicted in &mut is_predicted[wide.first..channel.bands] {
            *is_predicted = bits.flag()?;
        }
    }
    for (band, _) in bands.iter_mut().flatten().zip(is_predicted.iter().flatten()).filter(|x| *x.1)
    {
        band.predictor = Some(bits.size(12)?);
    }
    for (channel, bands) in channels.iter().zip(&mut *bands) {
        let mut level = 0;
        for band in &mut bands[wide.first..channel.bands] {
            let books = if wide.is_fine { &BOOKS_33 } else { &BOOKS_17 };
            level = match books.get(channel.level_book) {
                Some(book) => level + read_code(bits, book)?,
                None => bits.bits(if wide.is_fine { 4 } else { 3 })? as i32,
            };
            if !(0..if wide.is_fine { 16 } else { 8 }).contains(&level) {
                return Err(DAMAGED);
            }
            band.level = level as usize;
        }
    }
    for (channel, bands) in channels.iter().zip(&mut *bands) {
        let table: &[u32] = if channel.scale_book == 6 { &FINE_SCALES } else { &ROUGH_SCALES };
        let mut sum = 0;
        for band in &mut bands[wide.first..channel.bands] {
            sum = read_scale(bits, channel.scale_book, sum)?;
            let scale = usize::try_from(sum).ok().and_then(|sum| table.get(sum));
            band.scale = *scale.ok_or(DAMAGED)?;
        }
    }
    let mut books = vec![0; channels.len()];
    for (book, _) in books.iter_mut().zip(channels).filter(|(_, channel)| channel.joint > 0) {
        *book = bits.size(3)?;
        if *book == 7 {
            return Err(DAMAGED);
        }
    }
    let mut joint_scales = vec![Vec::new(); channels.len()];
    for ((channel, scales), book) in channels.iter().zip(&mut joint_scales).zip(books) {
        if channel.joint > 0 {
            for _ in channel.bands..channels[channel.joint - 1].bands {
                let index = usize::try_from(read_scale(bits, book, 0)? + 64).ok();
                scales.push(*index.and_then(|i| JOINT_SCALES.get(i)).ok_or(DAMAGED)?);
            }
        }
    }
    Ok(joint_scales)
}
