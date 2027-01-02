//! Decodes the lossless sound of DTS-HD.

mod heights;
mod mix;
mod samples;
mod sets;

pub(super) use self::mix::loudness;
use self::mix::{multiply, Mix};
use self::samples::Codes;
pub(super) use self::sets::find_speakers;
use self::sets::{Header, Set, DAMAGED};
use super::extension::Lossless;
use super::number::{limit, shift_round};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

/// How many samples from before the filter for two bands needs.
const HISTORY: usize = 8;

/// A decoded frame, lossless or not.
#[derive(Debug, Default)]
pub(super) struct Output {
    pub sample_rate: u32,
    pub speakers: Vec<Speaker>,
    /// The samples of each channel with 24 bits.
    pub samples: Vec<Vec<i32>>,
}

/// The samples of a set.
#[derive(Clone, Debug, Default)]
struct Sound {
    /// For each band and each channel.
    bands: Vec<Vec<Vec<i32>>>,
    /// The low bits of these samples. It is empty for bands without them.
    low_bits: Vec<Vec<Vec<i32>>>,
    /// The last samples of the low band of the frame before, for each channel.
    histories: Vec<[i32; HISTORY]>,
}

/// Collects the data of frames. A large frame can start in a packet before its own.
#[derive(Clone, Debug, Default)]
pub(super) struct Buffer {
    data: Vec<u8>,
    /// How many packets it takes until the first frame is complete.
    delay: usize,
}

const NO_START: DecodeError = DecodeError::Invalid("a lossless DTS frame starts in a lost packet");

impl Buffer {
    /// Adds the data of a packet, and gives the next frame.
    pub fn next(&mut self, lossless: &Lossless) -> Result<Vec<u8>> {
        let mut data = lossless.data;
        if self.data.is_empty() && Header::read(data).is_err() {
            // It starts in the middle of a frame.
            let start = lossless.start.ok_or(NO_START)?;
            data = data.get(start.offset..).ok_or(NO_START)?;
            self.delay = start.delay;
        } else {
            self.delay = self.delay.saturating_sub(1);
        }
        self.data.extend(data);
        if self.delay > 0 {
            return Err(NO_START);
        }
        let header = Header::read(&self.data);
        if let Some(size) = header.ok().map(|header| header.size) {
            if size <= self.data.len() {
                let rest = self.data.split_off(size);
                // There can be bytes without a meaning at the end.
                let frame = std::mem::replace(&mut self.data, rest);
                if self.data.iter().all(|&byte| byte == 0) {
                    self.data.clear();
                }
                return Ok(frame);
            }
        }
        self.data.clear();
        Err(DAMAGED)
    }
}

/// The sample rate that the normal frame needs to have for this lossless one.
pub(super) fn core_rate(data: &[u8], has_speakers: bool) -> Result<u32> {
    let header = Header::read(data)?;
    let mut bits = BitReader::new(data);
    bits.skip(8 * header.header_size)?;
    Ok(header.read_sets(&mut bits, has_speakers)?[0].band_rate())
}

/// Decodes a frame. `core` is the normal frame of the same packet.
///
/// If `with_heights` is true, it has the height channels of DTS:X too, if there are some.
pub(super) fn decode(
    data: &[u8],
    has_speakers: bool,
    with_heights: bool,
    core: Option<&Output>,
) -> Result<Output> {
    let header = Header::read(data)?;
    let mut bits = BitReader::new(data);
    bits.skip(8 * header.header_size)?;
    let mut sets = header.read_sets(&mut bits, has_speakers)?;
    let sizes = header.read_sizes(&mut bits, &sets)?;
    let whole = data;
    let mut data = data.get(bits.position() / 8..).ok_or(DAMAGED)?;
    let mut next: Option<Mix> = None;
    for set in sets.iter_mut().rev() {
        let Some(mix) = &mut set.mix else { continue };
        if let Some(next) = &next {
            mix.add_next(next);
        }
        next = Some(mix.clone());
    }
    let samples = header.samples();
    let mut sound: Vec<Sound> = sets.iter().map(|set| Sound::new(set, samples)).collect();
    let mut codes = vec![Codes::default(); sets.len()];
    let mut sizes = sizes.into_iter();
    for band in 0..sets[0].bands.len() {
        for segment in 0..header.segments {
            let start = segment << header.segment_bits;
            for ((set, sound), codes) in sets.iter().zip(&mut sound).zip(&mut codes) {
                let size = sizes.next().ok_or(DAMAGED)?;
                let (part, rest) = data.split_at_checked(size).ok_or(DAMAGED)?;
                data = rest;
                codes.read(part, set, band, start, header.segment_bits, sound)?;
            }
        }
    }

    for i in 0..sets.len() {
        let set = &sets[i];
        for (band, samples) in set.bands.iter().zip(&mut sound[i].bands) {
            band.predict(samples);
        }
        if set.is_difference.contains(&true) {
            let mix =
                sets[i + 1..].iter().find_map(|set| set.mix.as_ref()).filter(|_| set.is_in_order);
            let scales = mix.map(|mix| &mix.scales[set.before..]);
            set.add_core(core.ok_or(NO_CORE)?, &mut sound[i].bands[0], scales)?;
        }
        let Sound { bands, low_bits, .. } = &mut sound[i];
        for (band, (samples, low_bits)) in set.bands.iter().zip(bands.iter_mut().zip(low_bits)) {
            band.add_low_bits(samples, low_bits);
        }
    }
    for i in 1..sets.len() {
        let Some(mix) = sets[i].mix.clone() else { continue };
        for band in 0..sets[i].bands.len() {
            if sets[i].bands[band].is_mixed {
                mix.undo(&mut sets[..i], &mut sound[..=i], band);
            }
        }
    }

    let mut output = Output { sample_rate: sets[0].sample_rate, ..Output::default() };
    for (set, sound) in sets.iter().zip(sound) {
        let Sound { bands, histories, .. } = sound;
        let mut bands = bands.into_iter();
        let low = bands.next().unwrap_or_default();
        let samples: Vec<Vec<i32>> = match bands.next() {
            None => low,
            Some(high) => low
                .into_iter()
                .zip(high)
                .zip(histories)
                .map(|((low, high), history)| samples::join(low, high, &history))
                .collect(),
        };
        for (i, mut samples) in samples.into_iter().enumerate() {
            let shift = 24 - set.depth;
            let limit = 1 << (set.depth - 1);
            samples
                .iter_mut()
                .for_each(|sample| *sample = (*sample).clamp(-limit, limit - 1) << shift);
            output.speakers.push(set.speakers.get(i).copied().unwrap_or(Speaker::Unknown));
            output.samples.push(samples);
        }
    }
    // There are two names for the speakers at the sides. With both, the first pair is at the back.
    for (side, back) in
        [(Speaker::SideLeft, Speaker::BackLeft), (Speaker::SideRight, Speaker::BackRight)]
    {
        let mut sides = (0..output.speakers.len()).filter(|&i| output.speakers[i] == side);
        if let (Some(first), Some(_)) = (sides.next(), sides.next()) {
            if !output.speakers.contains(&back) {
                output.speakers[first] = back;
            }
        }
    }
    if with_heights {
        // The next part starts at a multiple of 4 bytes.
        let start = (whole.len() - data.len()).next_multiple_of(4);
        if let Some(data) = whole.get(start..) {
            // Without them, the other channels have all sounds.
            let _ = heights::add_heights(data, &header, &mut output);
        }
    }
    Ok(output)
}

const NO_CORE: DecodeError =
    DecodeError::Unsupported("lossless DTS that needs parts of the frame which are not decoded");

impl Set {
    /// The sample rate of each band.
    fn band_rate(&self) -> u32 {
        self.sample_rate / self.bands.len() as u32
    }

    /// Adds the sound of the normal DTS frame to the channels that are the difference to it.
    fn add_core(
        &self,
        core: &Output,
        samples: &mut [Vec<i32>],
        scales: Option<&[i32]>,
    ) -> Result<()> {
        if core.sample_rate != self.band_rate() {
            return Err(NO_CORE);
        }
        for (i, samples) in samples.iter_mut().enumerate().filter(|(i, _)| self.is_difference[*i]) {
            let speaker = self.speakers.get(i).ok_or(NO_CORE)?;
            let place = core.speakers.iter().position(|other| other == speaker);
            let core = &core.samples[place.ok_or(NO_CORE)?];
            let shift = 24 - self.depth + self.bands[0].low_bits[i].shift;
            if core.len() != samples.len() || shift > 24 {
                return Err(DAMAGED);
            }
            // The core has channels mixed into it, and is more quiet so that they fit.
            let scale = scales.map(|scales| scales[i]);
            for (sample, &core) in samples.iter_mut().zip(core) {
                let core = scale.map_or(core, |scale| multiply(core, scale, 16));
                *sample = sample.wrapping_add(limit(shift_round(core.into(), shift)));
            }
        }
        Ok(())
    }
}

impl Sound {
    fn new(set: &Set, samples: usize) -> Self {
        let empty = vec![vec![0; samples]; set.channels];
        let low_bits = set.bands.iter().map(|band| match band.low_size {
            0 => Vec::new(),
            _ => empty.clone(),
        });
        Sound {
            low_bits: low_bits.collect(),
            bands: vec![empty; set.bands.len()],
            histories: vec![[0; HISTORY]; set.channels],
        }
    }
}
