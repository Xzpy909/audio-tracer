//! Gets the objects of Dolby Atmos out of the channels ("joint object coding").
//!
//! The channels are a mix of all objects. For each object, the stream says how much of each channel
//! it takes in each band.

use super::filter_bank::{Analysis, Bands, Synthesis, BANDS, DELAY};
use super::object_tables::{
    Tree, CHANNEL_OF_5, CHANNEL_OF_7, COARSE, FINE, SPARSE_COARSE, SPARSE_FINE,
};
use crate::bits::BitReader;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::objects::metadata::{read_parts, Metadata, Use, MIXES, PLACES};
use crate::objects::scene::Scene;

const DAMAGED: DecodeError = DecodeError::Invalid("the objects of an E-AC-3 packet are damaged");

/// The mixes are for sounds that many samples before those of their packet. This makes all sounds of
/// objects later.
const LATE: usize = 10 * BANDS;

/// How much of each channel is in each band of an object.
type Mix = [[f32; BANDS]; 7];

/// What a packet says about objects.
#[derive(Clone)]
pub(super) struct Extra<'a> {
    places: BitReader<'a>,
    start: usize,
    mixes: BitReader<'a>,
}

/// Finds it in the data that a frame has for programs that know it. `fields` has where each piece of
/// this data starts.
pub(super) fn find_extra<'a>(data: &'a [u8], fields: &[usize]) -> Result<Option<Extra<'a>>> {
    for &start in fields {
        let Some([0x58, 0x38, high, low]) = data[start..].first_chunk() else { continue };
        let size = usize::from(*high) << 8 | usize::from(*low);
        let Some(content) = data[start + 4..].get(..size) else { continue };
        let parts = read_parts(content)?;
        let find = |kind| parts.iter().find(|part| part.kind == kind);
        if let (Some(places), Some(mixes)) = (find(PLACES), find(MIXES)) {
            let (places, start) = (places.bits.clone(), places.start);
            return Ok(Some(Extra { places, start, mixes: mixes.bits.clone() }));
        }
    }
    Ok(None)
}

/// Makes the objects of a stream.
#[derive(Clone, Debug)]
pub(super) struct Objects {
    scene: Scene,
    transform: Dct4,
    /// For each of the channels: the last samples, which are still to be used.
    late: Vec<Vec<f32>>,
    analysis: Vec<Analysis>,
    synthesis: Vec<Synthesis>,
    /// The last mix of each object, if there is one.
    mixes: Vec<Option<Box<Mix>>>,
    /// The number of the last packet.
    number: u32,
    gain: f32,
    is_turned: bool,
    /// The same for the channel for low frequencies.
    low: Vec<f32>,
}

/// How the mix of an object changes in a packet.
#[derive(Clone, Debug)]
struct Change {
    /// Whether it changes at once, and not over the whole packet.
    is_sudden: bool,
    /// One or two mixes, with the time at which they are reached. It is in groups of 64 samples.
    mixes: Vec<(usize, Box<Mix>)>,
}

/// The parts of a packet that say how to mix.
struct Header {
    channels: usize,
    /// Whether the encoder has turned the surround channels.
    is_turned: bool,
    gain: f32,
    number: u32,
    changes: Vec<Option<Change>>,
}

impl Objects {
    /// Makes a frame with objects from one with channels. `state` is kept from one packet to the
    /// next. Without `extra`, the objects go on as they are.
    pub fn run(state: &mut Option<Self>, frame: Frame, extra: Option<Extra>) -> Result<Frame> {
        let times = frame.len() / BANDS;
        let mut changes = Vec::new();
        if let Some(extra) = extra {
            let metadata = Metadata::read(extra.places)?;
            let header = Header::read(extra.mixes, times)?;
            let objects = header.changes.len();
            let is_same = |state: &Objects| {
                state.scene.has_uses(&metadata.uses)
                    && state.analysis.len() == header.channels
                    && state.synthesis.len() == objects
            };
            if !state.as_ref().is_some_and(is_same) {
                let is_low = |is_for: &&Use| **is_for == Use::Speaker(Speaker::LowFrequency);
                if metadata.uses.iter().filter(|is_for| !is_low(is_for)).count() != objects {
                    return Err(DAMAGED);
                }
                *state = Some(Objects {
                    scene: Scene::new(&metadata.uses),
                    transform: Dct4::new(BANDS),
                    late: vec![vec![0.0; LATE]; header.channels],
                    analysis: vec![Analysis::new(); header.channels],
                    synthesis: vec![Synthesis::new(); objects],
                    mixes: vec![None; objects],
                    number: header.number,
                    gain: 1.0,
                    is_turned: false,
                    low: vec![0.0; LATE + DELAY],
                });
            } else if let Some(state) = state {
                // If packets are missing, the mixes do not go on from the last ones.
                let next = if state.number == 1023 { 1 } else { state.number + 1 };
                if header.number != next {
                    state.mixes.fill(None);
                }
                state.number = header.number;
            }
            let state = state.as_mut().expect("it was made");
            state.scene.add(&metadata, extra.start + LATE + DELAY);
            state.gain = header.gain;
            state.is_turned = header.is_turned;
            changes = header.changes;
        }
        match state {
            Some(state) => state.mix(&frame, changes, times),
            None => Ok(frame),
        }
    }

    fn mix(
        &mut self,
        frame: &Frame,
        mut changes: Vec<Option<Change>>,
        times: usize,
    ) -> Result<Frame> {
        use Speaker::*;
        let find = |speaker| {
            let i = frame.speakers().iter().position(|&s| s == speaker);
            i.map(|i| &frame.channels()[i][..])
        };
        let mut inputs = Vec::new();
        for speakers in [
            &[FrontLeft][..],
            &[FrontRight],
            &[FrontCenter],
            &[SideLeft],
            &[SideRight],
            &[BackLeft, TopFrontLeft],
            &[BackRight, TopFrontRight],
        ]
        .into_iter()
        .take(self.analysis.len())
        {
            let input = speakers.iter().find_map(|&speaker| find(speaker));
            let error = DecodeError::Unsupported("objects in E-AC-3 with these channels");
            inputs.push(input.ok_or(error)?);
        }

        let bands: Vec<Vec<Bands>> = inputs
            .iter()
            .zip(&mut self.late)
            .zip(&mut self.analysis)
            .enumerate()
            .map(|(i, ((input, late), analysis))| {
                late.extend_from_slice(&input[..times * BANDS]);
                let input: Vec<f32> = late.drain(..times * BANDS).collect();
                let parts = input.chunks_exact(BANDS);
                let bands = parts.map(|part| analysis.run(part, &mut self.transform));
                // The encoder has turned the phase of the surround channels by 90 degrees, so that
                // they can be mixed for Pro Logic. This turns them back.
                let is_turned = self.is_turned && (i == 3 || i == 4);
                bands.map(|bands| if is_turned { bands.turn() } else { bands }).collect()
            })
            .collect();
        changes.resize(self.mixes.len(), None);
        let mut objects = Vec::new();
        for ((change, last), synthesis) in
            changes.into_iter().zip(&mut self.mixes).zip(&mut self.synthesis)
        {
            let mut samples = Vec::with_capacity(times * BANDS);
            for time in 0..times {
                let mut sum = Bands::SILENT;
                for (channel, bands) in bands.iter().enumerate() {
                    let bands = &bands[time];
                    let mut add = |mix: &Mix, share: f32| {
                        if share == 0.0 {
                            return;
                        }
                        let share = share * self.gain;
                        for (band, factor) in mix[channel].iter().enumerate() {
                            sum.re[band] += bands.re[band] * factor * share;
                            sum.im[band] += bands.im[band] * factor * share;
                        }
                    };
                    match &change {
                        Some(change) => {
                            let (before, after, share) = change.at(last.as_deref(), time);
                            add(before, 1.0 - share);
                            add(after, share);
                        }
                        None => {
                            if let Some(last) = last {
                                add(last, 1.0);
                            }
                        }
                    }
                }
                synthesis.run(sum, &mut self.transform, &mut samples);
            }
            if let Some(change) = change {
                *last = change.mixes.into_iter().last().map(|mix| mix.1);
            }
            objects.push(samples);
        }

        // Low frequencies are not in the mix.
        let length = times * BANDS;
        match find(LowFrequency) {
            Some(low) => self.low.extend_from_slice(&low[..length]),
            None => self.low.resize(self.low.len() + length, 0.0),
        }
        let low: Vec<f32> = self.low.drain(..length).collect();
        let mut objects = objects.into_iter();
        let sounds = self.scene.uses().map(|is_for| match is_for {
            Use::Speaker(LowFrequency) => low.clone(),
            _ => objects.next().unwrap_or_default(),
        });
        let sounds = sounds.collect();
        self.scene.build(frame.sample_rate(), sounds)
    }
}

impl Change {
    /// Gives the two mixes around a time, and the share of the second one. `last` is the one from
    /// before the packet.
    fn at<'a>(&'a self, last: Option<&'a Mix>, time: usize) -> (&'a Mix, &'a Mix, f32) {
        let mut before = last.unwrap_or(&self.mixes[0].1);
        let mut start = 0;
        for (end, mix) in &self.mixes {
            if time < *end {
                let share = (time + 1 - start) as f32 / (end - start) as f32;
                return (before, mix, if self.is_sudden { 0.0 } else { share });
            }
            (before, start) = (mix, *end);
        }
        (before, before, 0.0)
    }
}

/// How wide the bands of a mix are, in bands of the filter bank.
const WIDTHS: [&[usize]; 8] = [
    &[64],
    &[3, 11, 50],
    &[1, 2, 6, 14, 41],
    &[1, 1, 2, 4, 6, 9, 41],
    &[1, 1, 1, 2, 2, 2, 5, 9, 41],
    &[1, 1, 1, 1, 2, 2, 3, 3, 4, 5, 12, 29],
    &[1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 3, 4, 5, 12, 29],
    &[1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 4, 5, 6, 7, 16],
];

impl Header {
    /// `times` is how many groups of 64 samples the packet has.
    fn read(mut bits: BitReader, times: usize) -> Result<Self> {
        /// How the mixes of an object are stored.
        struct Form {
            widths: &'static [usize],
            is_sparse: bool,
            is_fine: bool,
            is_sudden: bool,
            ends: Vec<usize>,
        }

        let bits = &mut bits;
        let index = bits.bits(3)?;

        let channels = match index {
            0 | 3 => 5,
            1 | 2 | 4 => 7,
            _ => return Err(DecodeError::Unsupported("a new way to mix objects in E-AC-3")),
        };
        let objects = bits.size(6)? + 1;
        if objects > 16 {
            return Err(DAMAGED);
        }
        if bits.bits(3)? != 0 {
            return Err(DecodeError::Unsupported("a new way to mix objects in E-AC-3"));
        }
        let exponent = bits.bits(3)? as i32 - 4;
        let gain = (1.0 + bits.bits(5)? as f32 / 32.0) * 2f32.powi(exponent);
        let number = bits.bits(10)?;

        let mut forms = Vec::with_capacity(objects);
        for _ in 0..objects {
            if !bits.flag()? {
                forms.push(None);
                continue;
            }
            let widths = WIDTHS[bits.size(3)?];
            let is_sparse = bits.flag()?;
            let is_fine = bits.flag()?;
            let is_sudden = bits.flag()?;
            let count = bits.size(1)? + 1;
            let mut ends = Vec::with_capacity(count);
            for i in 1..=count {
                ends.push(if is_sudden { bits.size(5)? + 1 } else { times * i / count });
            }
            forms.push(Some(Form { widths, is_sparse, is_fine, is_sudden, ends }));
        }

        let mut changes = Vec::with_capacity(objects);
        for form in forms {
            let Some(form) = form else {
                changes.push(None);
                continue;
            };
            let mut mixes = Vec::with_capacity(form.ends.len());
            for end in form.ends {
                let mix = if form.is_sparse {
                    read_sparse_mix(bits, channels, form.widths, form.is_fine)?
                } else {
                    read_mix(bits, channels, form.widths, form.is_fine)?
                };
                mixes.push((end, mix));
            }
            changes.push(Some(Change { is_sudden: form.is_sudden, mixes }));
        }
        Ok(Header { channels, is_turned: index > 2, gain, number, changes })
    }
}

/// How many steps a factor has. The one in the middle is 0.
fn steps(is_fine: bool) -> usize {
    if is_fine {
        192
    } else {
        96
    }
}

/// Turns the number of a step into a factor.
fn factor(step: usize, is_fine: bool) -> f32 {
    let size = 820.0 / 4096.0 * if is_fine { 0.5 } else { 1.0 };
    (step as f32 - steps(is_fine) as f32 / 2.0) * size
}

/// Reads how much of each channel is in each band. Each step is stored as the distance to the one of
/// the band before.
fn read_mix(
    bits: &mut BitReader,
    channels: usize,
    widths: &[usize],
    is_fine: bool,
) -> Result<Box<Mix>> {
    let tree: &Tree = if is_fine { &FINE } else { &COARSE };
    let mut mix = Box::new([[0.0; BANDS]; 7]);
    for factors in &mut mix[..channels] {
        let mut step = steps(is_fine) / 2;
        let mut start = 0;
        for width in widths {
            step = (step + read_code(bits, tree)?) % steps(is_fine);
            factors[start..start + width].fill(factor(step, is_fine));
            start += width;
        }
    }
    Ok(mix)
}

/// Reads the same for an object that is in only one channel for each band.
fn read_sparse_mix(
    bits: &mut BitReader,
    channels: usize,
    widths: &[usize],
    is_fine: bool,
) -> Result<Box<Mix>> {
    let (tree, middle): (&Tree, _) =
        if is_fine { (&SPARSE_FINE, 100) } else { (&SPARSE_COARSE, 50) };
    let channel_tree: &Tree = if channels == 5 { &CHANNEL_OF_5 } else { &CHANNEL_OF_7 };
    let mut used = Vec::with_capacity(widths.len());
    let first = bits.size(3)?;
    if first >= channels {
        return Err(DAMAGED);
    }
    used.push(first);
    for i in 1..widths.len() {
        used.push((used[i - 1] + read_code(bits, channel_tree)?) % channels);
    }
    let mut mix = Box::new([[0.0; BANDS]; 7]);
    let (mut step, mut start) = (middle, 0);
    for (i, width) in widths.iter().enumerate() {
        if i > 0 && used[i] != used[i - 1] {
            step = middle;
        }
        step = (step + read_code(bits, tree)?) % steps(is_fine);
        mix[used[i]][start..start + width].fill(factor(step, is_fine));
        start += width;
    }
    Ok(mix)
}

fn read_code(bits: &mut BitReader, tree: &Tree) -> Result<usize> {
    let mut at = 0;
    loop {
        let next = tree[at][bits.size(1)?];
        if next < 0 {
            return Ok((-1 - next) as usize);
        }
        at = next as usize;
    }
}
