//! Reads where objects are ("object audio metadata"), and the containers that hold it.

use super::{Place, Zone};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

pub(crate) const DAMAGED: DecodeError = DecodeError::Invalid("the metadata of objects is damaged");

/// The kind of [`Part`] that says where objects are.
pub(crate) const PLACES: u32 = 11;
/// The kind of [`Part`] that says how to get objects out of the channels.
pub(crate) const MIXES: u32 = 14;

/// A part of a container.
#[derive(Clone)]
pub(crate) struct Part<'a> {
    pub kind: u32,
    /// The sample at which it starts to count.
    pub start: usize,
    pub bits: BitReader<'a>,
}

/// Reads the parts of a container, which starts at a full byte.
pub(crate) fn read_parts(data: &[u8]) -> Result<Vec<Part<'_>>> {
    let mut bits = BitReader::new(data);
    let version = bits.bits(2)?;
    if version == 3 {
        read_long(&mut bits, 2)?;
    }
    if version != 0 {
        return Err(DecodeError::Unsupported("a newer version of object metadata"));
    }
    if bits.bits(3)? == 7 {
        read_long(&mut bits, 3)?;
    }
    let mut parts = Vec::new();
    loop {
        let mut kind = bits.bits(5)?;
        if kind == 0 {
            return Ok(parts);
        }
        if kind == 31 {
            kind = kind.saturating_add(read_long(&mut bits, 5)?);
        }
        let has_start = bits.flag()?;
        let mut start = 0;
        if has_start {
            start = bits.size(11)?;
            bits.skip(1)?;
        }
        // How long it counts, and which others it belongs to
        for size in [11, 2] {
            if bits.flag()? {
                read_long(&mut bits, size)?;
            }
        }
        if bits.flag()? {
            bits.skip(8)?;
        }
        // What to do with it if it is not known
        if !bits.flag()? {
            let mut has_more = has_start;
            if !has_start && bits.flag()? {
                bits.skip(2)?;
                has_more = true;
            }
            if has_more {
                bits.skip(5 + 2)?;
            }
        }
        let size = read_long(&mut bits, 8)? as usize;
        if size > bits.remaining() / 8 {
            return Err(DAMAGED);
        }
        parts.push(Part { kind, start, bits: bits.split(8 * size)? });
    }
}

/// A number that has as many groups of bits as it needs.
fn read_long(bits: &mut BitReader, size: u32) -> Result<u32> {
    let mut value = bits.bits(size)?;
    while bits.flag()? {
        value = value.checked_add(1).and_then(|v| v.checked_mul(1 << size)).ok_or(DAMAGED)?;
        value |= bits.bits(size)?;
    }
    Ok(value)
}

/// What a channel of the stream is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Speaker(Speaker),
    Object,
}

/// Where the objects are from some time on.
#[derive(Clone, Debug)]
pub(crate) struct Update {
    /// In samples from the start of the packet.
    pub start: usize,
    /// How many samples it takes to get there.
    pub duration: usize,
    /// One for each channel, or none if it is silent.
    pub places: Vec<Option<Place>>,
}

/// What a packet says about objects.
#[derive(Clone, Debug)]
pub(crate) struct Metadata {
    pub uses: Vec<Use>,
    pub updates: Vec<Update>,
}

/// The speakers that channels can be for, in the order in which they are stored.
const SPEAKERS: [Speaker; 17] = {
    use Speaker::*;
    [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        SideLeft,
        SideRight,
        BackLeft,
        BackRight,
        TopFrontLeft,
        TopFrontRight,
        TopSideLeft,
        TopSideRight,
        TopBackLeft,
        TopBackRight,
        WideLeft,
        WideRight,
        LowFrequency2,
    ]
};

/// How many of [`SPEAKERS`] each bit of a short list stands for.
const GROUPS: [usize; 10] = [2, 1, 1, 2, 2, 2, 2, 2, 2, 1];

impl Metadata {
    /// Reads it from the content of a [`Part`].
    pub fn read(mut bits: BitReader) -> Result<Self> {
        let bits = &mut bits;
        if bits.bits(2)? != 0 {
            return Err(DecodeError::Unsupported("a newer version of object metadata"));
        }
        let mut count = bits.size(5)? + 1;
        if count == 32 {
            count += bits.size(7)?;
        }
        let uses = read_uses(bits, count)?;
        let has_choices = bits.flag()?;
        let mut elements = bits.size(4)?;
        if elements == 15 {
            elements += bits.size(5)?;
        }
        let mut updates = Vec::new();
        for _ in 0..elements {
            let kind = bits.bits(4)?;
            let mut size = bits.size(4)?;
            for _ in 0..3 {
                if !bits.flag()? {
                    break;
                }
                size = ((size + 1) << 4) + bits.size(4)?;
            }
            let size = (8 * (size + 1)).min(bits.remaining());
            // Some encoders write a size that is too small, so it does not limit what is read.
            let mut content = bits.clone();
            bits.skip(size)?;
            content.skip(if has_choices { 5 } else { 1 })?;
            match kind {
                1 => updates = read_updates(&mut content, &uses)?,
                5 => read_details(&mut content, &uses, &mut updates)?,
                _ => {}
            }
        }
        Ok(Metadata { uses, updates })
    }
}

/// Reads what the channels are for.
fn read_uses(bits: &mut BitReader, count: usize) -> Result<Vec<Use>> {
    const LOW: Use = Use::Speaker(Speaker::LowFrequency);
    let mut uses = Vec::new();
    if bits.flag()? {
        if bits.flag()? {
            uses.push(LOW);
        }
    } else {
        let content = bits.bits(4)?;
        if content & 1 != 0 {
            bits.skip(1)?;
            let lists = if bits.flag()? { bits.size(3)? + 2 } else { 1 };
            for _ in 0..lists {
                if bits.flag()? {
                    uses.push(LOW);
                    continue;
                }
                let mask = if bits.flag()? {
                    let groups = bits.bits(10)?;
                    let mut mask = 0;
                    let mut at = 0;
                    for (i, size) in GROUPS.into_iter().enumerate() {
                        if groups >> i & 1 == 1 {
                            mask |= ((1 << size) - 1) << at;
                        }
                        at += size;
                    }
                    mask
                } else {
                    bits.bits(17)?
                };
                let named = SPEAKERS.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1);
                uses.extend(named.map(|(_, &speaker)| Use::Speaker(speaker)));
            }
        }
        if content & 2 != 0 {
            return Err(DecodeError::Unsupported("a sound field besides objects"));
        }
        if content & 4 != 0 && bits.bits(5)? == 31 {
            bits.skip(7)?;
        }
        if content & 8 != 0 {
            let size = 8 * (bits.size(4)? + 1);
            bits.skip(size)?;
        }
    }
    if uses.len() > count {
        return Err(DAMAGED);
    }
    // The others are objects.
    uses.resize(count, Use::Object);
    Ok(uses)
}

/// Reads where the objects are.
fn read_updates(bits: &mut BitReader, uses: &[Use]) -> Result<Vec<Update>> {
    let offset = match bits.bits(2)? {
        0 => 0,
        1 => [8, 16, 18, 24][bits.size(2)?],
        2 => bits.size(5)?,
        _ => return Err(DAMAGED),
    };
    let count = bits.size(3)? + 1;
    let mut updates = Vec::with_capacity(count);
    for _ in 0..count {
        let start = offset + 32 * bits.size(6)?;
        let duration = match bits.bits(2)? {
            0 => 0,
            1 => 512,
            2 => 1536,
            _ if bits.flag()? => DURATIONS[bits.size(4)?],
            _ => bits.size(11)?,
        };
        updates.push(Update { start, duration, places: Vec::with_capacity(uses.len()) });
    }
    if !bits.flag()? {
        bits.skip(5)?;
    }
    let mut last_gains = [1.0; 8];
    for &is_for in uses {
        let mut last = Place { gain: 0.0, ..Place::MIDDLE };
        for (i, update) in updates.iter_mut().enumerate() {
            let is_silent = bits.flag()?;
            last = if is_silent {
                Place { gain: 0.0, ..Place::MIDDLE }
            } else {
                read_place(bits, &last, i == 0, is_for == Use::Object, last_gains[i])?
            };
            last_gains[i] = last.gain;
            update.places.push((!is_silent).then_some(last));
            if bits.flag()? {
                let size = 8 * (bits.size(4)? + 1);
                bits.skip(size)?;
            }
        }
    }
    Ok(updates)
}

/// Reads where an object is. `last` is where the update before this one has it, and `other_gain` is
/// the loudness of the object before this one.
fn read_place(
    bits: &mut BitReader,
    last: &Place,
    is_first: bool,
    is_object: bool,
    other_gain: f32,
) -> Result<Place> {
    /// Reads which settings are there. Without any, it is `None` for the usual ones.
    fn read_which(bits: &mut BitReader, is_first: bool, count: u32) -> Result<Option<u32>> {
        Ok(match if is_first { 1 } else { bits.bits(2)? } {
            0 => None,
            1 => Some((1 << count) - 1),
            2 => Some(0),
            _ => Some(bits.bits(count)? | 1 << count),
        })
    }

    let which = read_which(bits, is_first, 2)?;
    let mut gain = if which.is_some() { last.gain } else { 0.0 };
    let which = which.unwrap_or(0);
    if which & 1 != 0 {
        gain = match bits.bits(2)? {
            0 => 1.0,
            1 => 0.0,
            2 => {
                let number = bits.bits(6)? as i32;
                let decibels = if number < 15 { 15 - number } else { 14 - number };
                10f32.powf(decibels as f32 / 20.0)
            }
            _ => other_gain,
        };
    }
    // How important it is
    if which & 2 != 0 && !bits.flag()? {
        bits.skip(5)?;
    }
    if !is_object {
        return Ok(Place { gain, ..Place::MIDDLE });
    }

    let Some(which) = read_which(bits, is_first, 4)? else {
        return Ok(Place { gain, ..Place::MIDDLE });
    };
    let mut place = Place { gain, ..*last };
    if which == 0 {
        return Ok(place);
    }
    if which & 1 != 0 {
        let [x, y, z] = &mut place.position;
        if !is_first && bits.flag()? {
            *x += bits.signed(3)? as f32 / 31.0;
            *y -= bits.signed(3)? as f32 / 31.0;
            *z += bits.signed(3)? as f32 / 15.0;
        } else {
            *x = bits.bits(6)? as f32 / 31.0 - 1.0;
            *y = 1.0 - bits.bits(6)? as f32 / 31.0;
            let sign = if bits.flag()? { 1.0 } else { -1.0 };
            *z = sign * bits.bits(4)? as f32 / 15.0;
        }
        place.position = place.position.map(|value| value.clamp(-1.0, 1.0));
        // How far it is outside of the room
        if bits.flag()? && !bits.flag()? {
            bits.skip(4)?;
        }
    }
    if which & 2 != 0 {
        place.zone = match bits.bits(3)? {
            1 => Zone::NoBack,
            2 => Zone::NoSides,
            3 => Zone::CenterAndBack,
            4 => Zone::Front,
            5 => Zone::NoFront,
            _ => Zone::All,
        };
        place.can_be_above = bits.flag()?;
    }
    if which & 4 != 0 {
        let kind = bits.bits(2)?;
        let mut size = || Ok(bits.bits(5)? as f32 / 31.0);
        place.size = match kind {
            1 => [size()?; 3],
            2 => [size()?, size()?, size()?],
            _ => [0.0; 3],
        };
    }
    // How it moves with the size of the screen
    if which & 8 != 0 && bits.flag()? {
        bits.skip(3 + 2)?;
    }
    place.snap = bits.flag()?;
    Ok(place)
}

/// Reads more exact places, and how far objects are split.
fn read_details(bits: &mut BitReader, uses: &[Use], updates: &mut [Update]) -> Result<()> {
    if bits.flag()? {
        for_places(uses, updates, |place, last| {
            if !bits.flag()? {
                return Ok(());
            }
            place.split = match bits.bits(2)? {
                0 => [26, 29, 32, 63].map(|i: usize| SPLITS[i])[bits.size(2)?],
                1 => last,
                2 => SPLITS[bits.size(6)?],
                _ => {
                    bits.skip(6)?;
                    0.0
                }
            };
            Ok(())
        })?;
    }
    if bits.flag()? {
        for_places(uses, updates, |place, _| {
            if !bits.flag()? {
                return Ok(());
            }
            let which = bits.bits(3)?;
            for (i, unit) in [2.0 / 310.0, -2.0 / 310.0, 1.0 / 75.0].into_iter().enumerate() {
                if which >> i & 1 == 1 {
                    let value = place.position[i] + unit * [1.0, 2.0, -1.0, -2.0][bits.size(2)?];
                    place.position[i] = value.clamp(-1.0, 1.0);
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Calls a function for each object that is not silent, one update after the other. It also gets how
/// far the object was split in the update before.
fn for_places(
    uses: &[Use],
    updates: &mut [Update],
    mut change: impl FnMut(&mut Place, f32) -> Result<()>,
) -> Result<()> {
    for i in (0..uses.len()).filter(|&i| uses[i] == Use::Object) {
        let mut last = 0.0;
        for update in updates.iter_mut() {
            let Some(place) = &mut update.places[i] else {
                last = 0.0;
                continue;
            };
            change(place, last)?;
            last = place.split;
        }
    }
    Ok(())
}

/// How long a move can take, in samples.
const DURATIONS: [usize; 16] =
    [32, 64, 128, 256, 320, 480, 1000, 1001, 1024, 1600, 1601, 1602, 1920, 2000, 2002, 2048];

/// The values for how far an object is split into two.
#[rustfmt::skip]
const SPLITS: [f32; 64] = [
    0.0, 0.0, 0.004026, 0.00716, 0.012731, 0.020173, 0.028485, 0.04021,
    0.050582, 0.063601, 0.079914, 0.100299, 0.125666, 0.140532, 0.157027, 0.175282,
    0.195417, 0.217536, 0.241718, 0.268002, 0.296377, 0.326766, 0.359017, 0.392895,
    0.428081, 0.464184, 0.500755, 0.537316, 0.573389, 0.608529, 0.642346, 0.674524,
    0.704833, 0.733123, 0.75932, 0.783416, 0.805451, 0.825506, 0.843686, 0.860112,
    0.874914, 0.888222, 0.900168, 0.910875, 0.920461, 0.929035, 0.936698, 0.943544,
    0.949656, 0.955112, 0.95998, 0.964322, 0.968195, 0.974729, 0.979923, 0.98405,
    0.98733, 0.989935, 0.992874, 0.994955, 0.996817, 0.99821, 0.998993, 1.0,
];
