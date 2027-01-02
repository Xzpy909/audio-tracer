//! Finds the packets of a sound in an MP4 file. This is only for formats that are rarely elsewhere.

use crate::chunks::Order;
use crate::error::{DecodeError, Result};

const DAMAGED: DecodeError = DecodeError::Invalid("an MP4 file is damaged");

/// The parts of a file or of another part, with their names.
fn parts(mut rest: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = Order::Big.field(rest, 0, 4)?;
        let name = rest.get(4..8)?;
        let (head, size) = match size {
            // Up to the end
            0 => (8, rest.len()),
            1 => (16, usize::try_from(Order::Big.field(rest, 8, 8)?).unwrap_or(usize::MAX)),
            size => (8, size as usize),
        };
        let data = rest.get(head..size.min(rest.len()))?;
        rest = rest.get(size..).unwrap_or(&[]);
        Some((name, data))
    })
}

fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, &name| {
        parts(data).find(|(other, _)| other == name).map(|(_, data)| data)
    })
}

/// The settings and the packets of a track.
pub(crate) struct Track<'a> {
    /// What the file has for the decoder (`AudioSpecificConfig`).
    pub settings: &'a [u8],
    /// Those at the end can be missing if the file is cut off.
    pub packets: Vec<&'a [u8]>,
}

/// Finds the first track of the MPEG-4 formats whose settings are right.
pub(crate) fn find_track(file: &[u8], is_right: impl Fn(&[u8]) -> bool) -> Result<Track<'_>> {
    if file.get(4..8) != Some(b"ftyp") {
        return Err(DecodeError::Invalid("this is not an MP4 file"));
    }
    let movie = find(file, &[b"moov"]).ok_or(DAMAGED)?;
    for (_, track) in parts(movie).filter(|(name, _)| name == b"trak") {
        let Some(table) = find(track, &[b"mdia", b"minf", b"stbl"]) else { continue };
        let settings = find(table, &[b"stsd"])
            .and_then(|list| find(list.get(8..)?, &[b"mp4a"]))
            .and_then(|sound| find(sound.get(28..)?, &[b"esds"]))
            .and_then(|parts| settings(parts.get(4..)?));
        if let Some(settings) = settings.filter(|settings| is_right(settings)) {
            return Ok(Track { settings, packets: packets(file, table).ok_or(DAMAGED)? });
        }
    }
    Err(DecodeError::Unsupported("this kind of sound in an MP4 file"))
}

/// Finds the packets of the first track with this kind of sound.
pub(crate) fn find_packets<'a>(file: &'a [u8], kind: &[u8; 4]) -> Result<Vec<&'a [u8]>> {
    let movie = find(file, &[b"moov"]).ok_or(DAMAGED)?;
    for (_, track) in parts(movie).filter(|(name, _)| name == b"trak") {
        let Some(table) = find(track, &[b"mdia", b"minf", b"stbl"]) else { continue };
        let list = find(table, &[b"stsd"]).and_then(|list| list.get(8..));
        if list.and_then(|list| find(list, &[kind])).is_some() {
            return packets(file, table).ok_or(DAMAGED);
        }
    }
    Err(DecodeError::Unsupported("this kind of sound in an MP4 file"))
}

/// Goes through the parts that are in each other, up to the settings for the decoder.
fn settings(mut data: &[u8]) -> Option<&[u8]> {
    loop {
        let (&kind, mut rest) = data.split_first()?;
        let mut size = 0usize;
        for _ in 0..4 {
            let (&byte, after) = rest.split_first()?;
            size = size << 7 | usize::from(byte & 127);
            rest = after;
            if byte & 128 == 0 {
                break;
            }
        }
        data = match kind {
            3 => {
                // Three flags for what else is there
                let flags = *rest.get(2)?;
                let mut skip = 3 + if flags & 128 != 0 { 2 } else { 0 };
                if flags & 64 != 0 {
                    skip += 1 + usize::from(*rest.get(skip)?);
                }
                rest.get(skip + if flags & 32 != 0 { 2 } else { 0 }..)?
            }
            4 => rest.get(13..)?,
            5 => return Some(&rest[..size.min(rest.len())]),
            _ => rest.get(size..)?,
        };
    }
}

fn packets<'a>(file: &'a [u8], table: &[u8]) -> Option<Vec<&'a [u8]>> {
    let number =
        |data: &[u8], at: usize| Order::Big.field(data, at, 4).map(|number| number as usize);
    let sizes = find(table, &[b"stsz"])?;
    let (size, count) = (number(sizes, 4)?, number(sizes, 8)?);
    let groups = find(table, &[b"stsc"])?.get(8..)?;
    let (places, width) = match find(table, &[b"stco"]) {
        Some(places) => (places, 4),
        None => (find(table, &[b"co64"])?, 8),
    };
    let places = places.get(8..)?.chunks_exact(width).map(|place| Order::Big.number(place));
    let mut packets = Vec::new();
    let mut group = 0;
    for (i, place) in places.enumerate() {
        // Each group says from which place on it counts, from 1.
        while number(groups, 12 * (group + 1)).is_some_and(|first| first <= i + 1) {
            group += 1;
        }
        let mut place = usize::try_from(place).ok()?;
        for _ in 0..number(groups, 12 * group + 4)? {
            if packets.len() == count {
                return Some(packets);
            }
            let size = if size == 0 { number(sizes, 12 + 4 * packets.len())? } else { size };
            let Some(packet) = place.checked_add(size).and_then(|end| file.get(place..end)) else {
                return Some(packets);
            };
            packets.push(packet);
            place += size;
        }
    }
    Some(packets)
}
