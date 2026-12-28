//! Reads the samples of the bands of a frame.

use super::codebooks::*;
use super::filter::BANDS;
use super::header::Header;
use super::tables::*;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

const DAMAGED: DecodeError = DecodeError::Invalid("a DTS frame is damaged");

/// Factors for the last four samples of a band, to predict the next one: 4096 groups of four
/// numbers with 16 bits, in steps of 1/8192.
static PREDICTORS: &[u8; 32768] = include_bytes!("predictors.bin");

/// The samples of high bands: 1024 groups of 32 numbers with 8 bits, in steps of 1/16.
static HIGH_BANDS: &[u8; 32768] = include_bytes!("high_bands.bin");

/// The samples of all bands of a channel. The first index is the band.
pub(super) type Bands = Vec<Vec<f32>>;

/// The last four samples of each band, with the newest one first.
pub(super) type Last = [[f32; 4]; BANDS];

/// The settings of a channel for the whole frame.
#[derive(Clone, Default)]
struct Channel {
    /// How many bands there are.
    bands: usize,
    /// The first one of the high bands, which are stored in another way.
    high: usize,
    /// The number of the channel that has the other bands, from 1 on.
    joint: usize,
    change_book: usize,
    scale_book: usize,
    level_book: usize,
    /// For each level from 1 to 10: the number of the code book, and a factor.
    books: [usize; 10],
    factors: [f32; 10],
}

/// The settings of a band for a part of the frame.
#[derive(Clone, Copy, Default)]
struct Band {
    predictor: Option<usize>,
    /// How exact the samples are.
    level: usize,
    /// The group of samples from which on the second scale is used, or 0.
    change: usize,
    scales: [f32; 2],
}

/// Reads the bands of all channels, and the samples for low frequencies. `last` has a value for
/// each channel.
pub(super) fn read_bands(
    header: &Header,
    bits: &mut BitReader,
    last: &mut [Last],
) -> Result<(Vec<Bands>, Vec<f32>)> {
    let parts = bits.size(4)? + 1;
    let count = bits.size(3)? + 1;
    if count != last.len() {
        return Err(DecodeError::Invalid("a DTS frame has a wrong number of channels"));
    }
    let channels = read_channels(bits, count, header.has_checks)?;
    if !header.uses_last {
        last.fill([[0.0; 4]; BANDS]);
    }
    let mut output = vec![vec![vec![0.0; header.band_samples]; BANDS]; count];
    let mut low = Vec::new();
    let mut start = 0;
    for _ in 0..parts {
        // Each group has 8 samples for each band. Only the last one of a stream can have less.
        let groups = bits.size(2)? + 1;
        let end = start
            + match bits.size(3)? {
                0 => 8 * groups,
                rest => 8 * (groups - 1) + rest,
            };
        if end > header.band_samples {
            return Err(DAMAGED);
        }
        let (bands, joint_scales) = read_settings(header, bits, &channels, groups)?;

        for (channel, (bands, output)) in channels.iter().zip(bands.iter().zip(&mut output)) {
            for band in channel.high..channel.bands {
                let samples = &HIGH_BANDS[32 * bits.size(10)?..][..end - start];
                let scale = bands[band].scales[0] / 16.0;
                for (output, &sample) in output[band][start..end].iter_mut().zip(samples) {
                    *output = f32::from(sample as i8) * scale;
                }
            }
        }
        if let Some(step) = header.low_frequency {
            let from = low.len();
            for _ in 0..256 * groups / step {
                low.push(bits.signed(8)? as f32);
            }
            let scale = *FINE_SCALES.get(bits.size(8)?).ok_or(DAMAGED)?;
            // This also brings full loudness to 1.
            let scale = scale as f32 * 0.035 / (1 << 23) as f32;
            low[from..].iter_mut().for_each(|sample| *sample *= scale);
        }
        for group in 0..groups {
            for (channel, (bands, output)) in channels.iter().zip(bands.iter().zip(&mut output)) {
                for (band, output) in bands.iter().zip(output).take(channel.high) {
                    let output = &mut output[start + 8 * group..end];
                    let count = output.len().min(8);
                    let mut samples = [0; 8];
                    let samples = &mut samples[..count];
                    let factor = read_samples(bits, channel, band.level, samples)?;
                    let is_changed = band.change > 0 && group >= band.change;
                    let steps = if header.is_fine { &FINE_STEPS } else { &STEPS };
                    let step = steps[band.level] as f32 / (1 << 22) as f32;
                    let scale = step * factor * band.scales[usize::from(is_changed)];
                    for (output, &mut sample) in output.iter_mut().zip(samples) {
                        *output = sample as f32 * scale;
                    }
                }
            }
            if (header.has_more_words || group == groups - 1) && bits.bits(16)? != 0xffff {
                return Err(DAMAGED);
            }
        }

        for (last, (bands, output)) in last.iter().zip(bands.iter().zip(&mut output)) {
            for ((band, last), samples) in bands.iter().zip(last).zip(output) {
                if let Some(predictor) = band.predictor {
                    predict(&mut samples[start..end], last, predictor);
                }
            }
        }
        for (i, (channel, scales)) in channels.iter().zip(joint_scales).enumerate() {
            for (band, scale) in (channel.bands..).zip(scales) {
                for sample in start..end {
                    output[i][band][sample] = output[channel.joint - 1][band][sample] * scale;
                }
            }
        }
        for (last, output) in last.iter_mut().zip(&output) {
            for (last, samples) in last.iter_mut().zip(output) {
                for (last, &sample) in last.iter_mut().zip(samples[start..end].iter().rev()) {
                    *last = sample;
                }
            }
        }
        start = end;
    }
    Ok((output, low))
}

/// Adds what is expected from the samples before.
fn predict(samples: &mut [f32], last: &[f32; 4], predictor: usize) {
    let factors: [f32; 4] = std::array::from_fn(|i| {
        let at = 8 * predictor + 2 * i;
        f32::from(i16::from_le_bytes([PREDICTORS[at], PREDICTORS[at + 1]])) / 8192.0
    });
    let mut last = *last;
    for sample in samples {
        *sample += last.iter().zip(factors).map(|(last, factor)| last * factor).sum::<f32>();
        last.rotate_right(1);
        last[0] = *sample;
    }
}

/// Reads the settings of all channels for the whole frame.
fn read_channels(bits: &mut BitReader, count: usize, has_checks: bool) -> Result<Vec<Channel>> {
    let mut channels = vec![Channel { factors: [1.0; 10], ..Channel::default() }; count];
    for channel in &mut channels {
        channel.bands = bits.size(5)? + 2;
    }
    for channel in &mut channels {
        channel.high = bits.size(5)? + 1;
    }
    for channel in &mut channels {
        channel.joint = bits.size(3)?;
    }
    for channel in &mut channels {
        channel.change_book = bits.size(2)?;
    }
    for channel in &mut channels {
        channel.scale_book = bits.size(3)?;
    }
    for channel in &mut channels {
        channel.level_book = bits.size(3)?;
    }
    let is_valid = |channel: &Channel| {
        channel.bands <= BANDS
            && channel.high <= channel.bands
            && channel.joint <= count
            && channel.scale_book < 7
            && channel.level_book < 7
    };
    if !channels.iter().all(is_valid) {
        return Err(DAMAGED);
    }
    let size = |level| [1, 2, 2, 2, 2, 3, 3, 3, 3, 3][level];
    for level in 0..10 {
        for channel in &mut channels {
            channel.books[level] = bits.size(size(level))?;
        }
    }
    for level in 0..10 {
        for channel in &mut channels {
            // The last number is for samples without a code book.
            if channel.books[level] < (1 << size(level)) - 1 {
                channel.factors[level] = [1.0, 1.125, 1.25, 1.4375][bits.size(2)?];
            }
        }
    }
    if has_checks {
        bits.skip(16)?;
    }
    Ok(channels)
}

/// Reads the settings of all bands for a part of the frame. The second value is how loud the bands
/// are that come from another channel.
#[allow(clippy::type_complexity)]
fn read_settings(
    header: &Header,
    bits: &mut BitReader,
    channels: &[Channel],
    groups: usize,
) -> Result<(Vec<[Band; BANDS]>, Vec<Vec<f32>>)> {
    let mut bands = vec![[Band::default(); BANDS]; channels.len()];
    let mut is_predicted = vec![[false; BANDS]; channels.len()];
    for (channel, is_predicted) in channels.iter().zip(&mut is_predicted) {
        for is_predicted in &mut is_predicted[..channel.bands] {
            *is_predicted = bits.flag()?;
        }
    }
    for (bands, is_predicted) in bands.iter_mut().zip(&is_predicted) {
        for (band, _) in
            bands.iter_mut().zip(is_predicted).filter(|(_, is_predicted)| **is_predicted)
        {
            band.predictor = Some(bits.size(12)?);
        }
    }
    for (channel, bands) in channels.iter().zip(&mut bands) {
        for band in &mut bands[..channel.high] {
            band.level = match channel.level_book {
                5 => bits.size(4)?,
                6 => bits.size(5)?,
                book => read_code(bits, LEVEL_BOOKS[book])? as usize,
            };
            if band.level >= STEPS.len() {
                return Err(DAMAGED);
            }
        }
    }
    if groups > 1 {
        for (channel, bands) in channels.iter().zip(&mut bands) {
            for band in bands[..channel.high].iter_mut().filter(|band| band.level > 0) {
                band.change = read_code(bits, CHANGE_BOOKS[channel.change_book])? as usize;
            }
        }
    }
    for (channel, bands) in channels.iter().zip(&mut bands) {
        let mut sum = 0;
        let mut read = || {
            let table: &[u32] = if channel.scale_book == 6 { &FINE_SCALES } else { &ROUGH_SCALES };
            sum = read_scale(bits, channel.scale_book, sum)?;
            let scale = usize::try_from(sum).ok().and_then(|sum| table.get(sum));
            // This also brings full loudness to 1.
            scale.map(|&scale| scale as f32 / (1 << 23) as f32).ok_or(DAMAGED)
        };
        for (i, band) in bands[..channel.bands].iter_mut().enumerate() {
            if i >= channel.high || band.level > 0 {
                band.scales[0] = read()?;
                if band.change > 0 {
                    band.scales[1] = read()?;
                }
            }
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
    if header.has_compression {
        bits.skip(8)?;
    }
    if header.has_checks {
        bits.skip(16)?;
    }
    Ok((bands, joint_scales))
}

/// Reads the number of a scale. The code books have the difference to the last one.
fn read_scale(bits: &mut BitReader, book: usize, last: i32) -> Result<i32> {
    Ok(match book {
        5 => bits.bits(6)? as i32,
        6 => bits.bits(7)? as i32,
        _ => last + read_code(bits, SCALE_BOOKS[book])?,
    })
}

/// Reads up to eight samples of a band, without their scale. Gives a factor for the scale.
fn read_samples(
    bits: &mut BitReader,
    channel: &Channel,
    level: usize,
    samples: &mut [i32],
) -> Result<f32> {
    let books: &[&[Code]] = match level {
        0 => return Ok(1.0),
        1 => &BOOKS_3,
        2 => &BOOKS_5,
        3 => &BOOKS_7,
        4 => &BOOKS_9,
        5 => &BOOKS_13,
        6 => &BOOKS_17,
        7 => &BOOKS_25,
        8 => &BOOKS_33,
        9 => &BOOKS_65,
        10 => &BOOKS_129,
        _ => &[],
    };
    if let Some(book) = channel.books.get(level - 1).and_then(|&book| books.get(book)) {
        for sample in samples {
            *sample = read_code(bits, book)?;
        }
        return Ok(channel.factors[level - 1]);
    }
    if level > 7 {
        for sample in samples {
            *sample = bits.signed(level as u32 - 3)?;
        }
        return Ok(1.0);
    }
    // Four samples are one number.
    let size = [7, 10, 12, 13, 15, 17, 19][level - 1];
    let steps = [3, 5, 7, 9, 13, 17, 25][level - 1];
    for samples in samples.chunks_mut(4) {
        let is_whole = samples.len() == 4;
        let mut code = bits.bits(size)?;
        for sample in samples {
            *sample = (code % steps) as i32 - (steps as i32 - 1) / 2;
            code /= steps;
        }
        // With less than four samples, the rest of the code is for samples that nobody needs.
        if is_whole && code > 0 {
            return Err(DAMAGED);
        }
    }
    Ok(1.0)
}

/// Reads a value with a code book. The books have every possible code.
#[inline]
fn read_code(bits: &mut BitReader, book: &[Code]) -> Result<i32> {
    let next = (bits.ahead() >> 48) as u16;
    let (_, size, value) = book[book.partition_point(|code| code.0 <= next) - 1];
    bits.skip(usize::from(size))?;
    Ok(i32::from(value))
}
