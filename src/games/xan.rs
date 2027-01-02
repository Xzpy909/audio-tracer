//! The sound of Origin games after Wing Commander III, in AVI files. Each code is a change to the last
//! sample, and says how large the next ones are.

use super::{limit, number, split, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_SOUND};
use crate::chunks::{Chunk, Layout, Order};
use crate::error::Result;

const AVI: Layout = Layout { order: Order::Little, name: 4, size: 4, counted: 0, align: 2 };

/// The settings of the sound in an AVI file, and the two digits that its packets start with.
fn settings(file: &[u8]) -> Option<(&[u8], [u8; 2])> {
    let list = |data: &[u8], name: &[u8; 4]| data.starts_with(name);
    if !file.starts_with(b"RIFF") || file.get(8..12) != Some(b"AVI ") {
        return None;
    }
    let head = AVI.chunks(&file[12..]).find(|chunk| list(chunk.data, b"hdrl"))?;
    let streams = AVI.chunks(&head.data[4..]).filter(|chunk| list(chunk.data, b"strl"));
    for (i, stream) in streams.take(10).enumerate() {
        let mut parts = AVI.chunks(&stream.data[4..]);
        let Some(start) = parts.find(|part| part.name == b"strh") else { continue };
        let format = parts.find(|part| part.name == b"strf");
        if let (true, Some(format)) = (list(start.data, b"auds"), format) {
            // Some files only say here what it is, and some only in the settings.
            let is_xan = start.data.get(4..8) == Some(b"Axan") || format.data.starts_with(b"JY");
            return is_xan.then_some((format.data, [b'0', b'0' + i as u8]));
        }
    }
    None
}

pub(super) fn is_xan(file: &[u8]) -> bool {
    settings(file).is_some()
}

pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let (format, digits) = settings(file).ok_or(NO_SOUND)?;
    let channels = number(format, 2, 2)?;
    if !(1..=2).contains(&channels) {
        return Err(NO_SOUND);
    }
    let sample_rate = number(format, 4, 4)? as u32;
    let is_movie = |chunk: &Chunk| chunk.name == b"LIST" && chunk.data.starts_with(b"movi");
    let movie = AVI.chunks(&file[12..]).find(is_movie).ok_or(CUT_OFF)?;
    let mut packets = Vec::new();
    for chunk in AVI.chunks(&movie.data[4..]) {
        if chunk.name == b"LIST" && chunk.data.starts_with(b"rec ") {
            let parts = AVI.chunks(&chunk.data[4..]);
            packets
                .extend(parts.filter(|part| part.name.starts_with(&digits)).map(|part| part.data));
        } else if chunk.name.starts_with(&digits) {
            packets.push(chunk.data);
        }
    }
    Ok(Sound::new(sample_rate, channels, packets, AnyDecoder::Xan(Decoder { channels })))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    channels: usize,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let (first, codes) = packet.split_at_checked(2 * self.channels).ok_or(DAMAGED)?;
        let mut last: Vec<i32> = super::plain::wide(first).collect();
        let mut shifts = [4; 2];
        let samples = codes.iter().enumerate().map(|(i, &code)| {
            let (last, shift) = (&mut last[i % self.channels], &mut shifts[i % self.channels]);
            let change = i32::from(code as i8 & !3) << 8;
            *shift = match code & 3 {
                3 => *shift + 1,
                size => (*shift - 2 * i32::from(size)).max(0),
            };
            *last = limit(*last + (change >> (*shift).min(31)));
            *last
        });
        Ok(split(samples, self.channels))
    }
}
