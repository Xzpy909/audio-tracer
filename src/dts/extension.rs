//! The header of an extension, which says what is in it and where.

use super::header::EXTENSION_SYNC;
use super::more::Parts;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

const DAMAGED: DecodeError = DecodeError::Invalid("a DTS-HD extension is damaged");

/// Lossless sound in an extension.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lossless<'a> {
    pub data: &'a [u8],
    /// Where the first frame starts, if one starts here.
    pub start: Option<Start>,
    /// Whether each channel is for one speaker.
    pub has_speakers: bool,
}

/// Where a decoder can start.
#[derive(Clone, Copy, Debug)]
pub(super) struct Start {
    /// In bytes, from the start of the data.
    pub offset: usize,
    /// How many packets later the frame is complete.
    pub delay: usize,
}

/// The settings that are the same for all sounds of an extension.
#[derive(Default)]
struct Settings {
    /// How many bits a size has.
    size_bits: u32,
    /// Whether the sounds have a description.
    is_described: bool,
    /// For each way to mix the sound with another one: how many channels that has. It is `None`
    /// if there is nothing about mixing.
    mixes: Option<Vec<u32>>,
}

/// The sound in the extensions after a frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Sound<'a> {
    pub lossless: Option<Lossless<'a>>,
    pub parts: Parts<'a>,
}

/// Finds the sound in the extensions after a frame. It is the first lossless one if there are more.
pub(super) fn find_sound(mut data: &[u8]) -> Result<Sound<'_>> {
    let mut first = None;
    while data.starts_with(&EXTENSION_SYNC) {
        let size = extension_size(data)?;
        let extension = data.get(..size).ok_or(DAMAGED)?;
        let sound = read_extension(extension)?;
        if sound.lossless.is_some() {
            return Ok(sound);
        }
        first.get_or_insert(sound);
        data = &data[size..];
    }
    Ok(first.unwrap_or_default())
}

/// The size of an extension in bytes, from its start.
pub(super) fn extension_size(data: &[u8]) -> Result<usize> {
    let mut bits = BitReader::new(data);
    bits.skip(32 + 8 + 2)?;
    let is_large = bits.flag()?;
    bits.skip(if is_large { 12 } else { 8 })?;
    Ok(bits.size(if is_large { 20 } else { 16 })? + 1)
}

fn read_extension(data: &[u8]) -> Result<Sound<'_>> {
    let mut bits = BitReader::new(data);
    bits.skip(32 + 8)?;
    let index = bits.bits(2)?;
    let is_large = bits.flag()?;
    let header_size = bits.size(if is_large { 12 } else { 8 })? + 1;
    let mut settings =
        Settings { size_bits: if is_large { 20 } else { 16 }, ..Settings::default() };
    bits.skip(settings.size_bits as usize)?;
    settings.is_described = bits.flag()?;
    let mut count = 1;
    if settings.is_described {
        // The clock and the length of a frame
        bits.skip(2 + 3)?;
        if bits.flag()? {
            bits.skip(36)?;
        }
        let programs = bits.size(3)? + 1;
        count = bits.size(3)? + 1;
        let mut masks = Vec::new();
        for _ in 0..programs {
            masks.push(bits.bits(index + 1)?);
        }
        for mask in masks {
            bits.skip(8 * mask.count_ones() as usize)?;
        }
        if bits.flag()? {
            bits.skip(2)?;
            let mask_size = 4 * (bits.bits(2)? + 1);
            let mut mixes = Vec::new();
            for _ in 0..=bits.bits(2)? {
                mixes.push(count_speakers(bits.bits(mask_size)?));
            }
            settings.mixes = Some(mixes);
        }
    }
    let mut sizes = Vec::new();
    for _ in 0..count {
        sizes.push(bits.size(settings.size_bits)? + 1);
    }
    let mut start = header_size;
    let mut first = None;
    for size in sizes {
        let data = data.get(start..start + size).ok_or(DAMAGED)?;
        let next = bits.position() + 8 * (bits.clone().size(9)? + 1);
        let sound = read_sound(&mut bits, &settings, data)?;
        if sound.lossless.is_some() {
            return Ok(sound);
        }
        first.get_or_insert(sound);
        bits.skip(next.checked_sub(bits.position()).ok_or(DAMAGED)?)?;
        start += size;
    }
    Ok(first.unwrap_or_default())
}

/// Some bits of a mask stand for two speakers.
fn count_speakers(mask: u32) -> u32 {
    mask.count_ones() + (mask & 0xae66).count_ones()
}

/// Reads the description of one of the sounds.
fn read_sound<'a>(bits: &mut BitReader, settings: &Settings, data: &'a [u8]) -> Result<Sound<'a>> {
    bits.skip(9 + 3)?;
    let mut has_speakers = false;
    let mut has_stereo_mix = false;
    let mut has_surround_mix = false;
    let mut channels = 0;
    if settings.is_described {
        if bits.flag()? {
            bits.skip(4)?;
        }
        // The language
        if bits.flag()? {
            bits.skip(24)?;
        }
        if bits.flag()? {
            let size = bits.size(10)? + 1;
            bits.skip(8 * size)?;
        }
        // The depth and the sample rate
        bits.skip(5 + 4)?;
        channels = bits.size(8)? + 1;
        has_speakers = bits.flag()?;
        if has_speakers {
            has_stereo_mix = channels > 2 && bits.flag()?;
            has_surround_mix = channels > 6 && bits.flag()?;
            let mut mask_size = 0;
            if bits.flag()? {
                mask_size = 4 * (bits.bits(2)? + 1);
                bits.skip(mask_size as usize)?;
            }
            // Other places for the speakers
            let count = bits.size(3)?;
            let mut speakers = Vec::new();
            for _ in 0..count {
                speakers.push(count_speakers(bits.bits(mask_size)?));
            }
            for speakers in speakers {
                let size = bits.bits(5)? + 1;
                for _ in 0..speakers {
                    let mask = bits.bits(size)?;
                    bits.skip(5 * mask.count_ones() as usize)?;
                }
            }
        } else {
            bits.skip(3)?;
        }
    }
    // How loud to play this
    let has_compression = bits.flag()?;
    if has_compression {
        bits.skip(8)?;
    }
    if bits.flag()? {
        bits.skip(5)?;
    }
    if has_compression && has_stereo_mix {
        bits.skip(8)?;
    }
    if let Some(mixes) = &settings.mixes {
        if bits.flag()? {
            bits.skip(1 + 6)?;
            let is_free = bits.bits(2)? == 3;
            bits.skip(if is_free { 8 } else { 3 })?;
            let is_separate = bits.flag()?;
            for &mix in mixes {
                bits.skip(if is_separate { 6 * mix as usize } else { 6 })?;
            }
            channels += if has_surround_mix { 6 } else { 0 } + if has_stereo_mix { 2 } else { 0 };
            for &mix in mixes {
                for _ in 0..channels {
                    let mask = bits.bits(mix)?;
                    bits.skip(6 * mask.count_ones() as usize)?;
                }
            }
        }
    }

    // What else there is comes before the lossless part.
    let mut offset = 0;
    let mut sound = Sound::default();
    match bits.bits(2)? {
        0 => {
            let parts = bits.bits(12)?;
            let mut read = |mask, size, has_time| {
                if parts & mask == 0 {
                    return Ok(None);
                }
                let start = offset;
                offset += bits.size(size)? + 1;
                if has_time && bits.flag()? {
                    bits.skip(2)?;
                }
                data.get(start..offset).ok_or(DAMAGED).map(Some)
            };
            read(0x10, 14, true)?;
            sound.parts.detail = read(0x20, 14, false)?;
            sound.parts.channels = read(0x40, 14, false)?;
            sound.parts.wide = read(0x80, 12, false)?;
            read(0x100, 14, true)?;
            if parts & 0x200 == 0 {
                return Ok(sound);
            }
        }
        1 => {}
        _ => return Ok(sound),
    }
    let size = bits.size(settings.size_bits)? + 1;
    let mut start = None;
    if bits.flag()? {
        bits.skip(4)?;
        let delay_bits = bits.bits(5)? + 1;
        let delay = bits.size(delay_bits)?;
        start = Some(Start { delay, offset: bits.size(settings.size_bits)? });
    }
    let data = data.get(offset..offset + size).ok_or(DAMAGED)?;
    sound.lossless = Some(Lossless { data, start, has_speakers });
    Ok(sound)
}
