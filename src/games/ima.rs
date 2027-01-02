//! Files of games with their own kinds of the ADPCM of the IMA.

use super::{limit, number, Decoder as AnyDecoder, Sound, CUT_OFF, DAMAGED, NO_FORMAT, NO_SOUND};
use crate::adpcm::STEPS;
use crate::error::{DecodeError, Result};

/// What the first sample and the first step of a channel are.
pub(super) type Start = (i32, usize);

fn sound<'a>(sample_rate: usize, packets: Vec<&'a [u8]>, decoder: Decoder) -> Result<Sound<'a>> {
    let channels = decoder.states.len();
    let sample_rate = sample_rate as u32;
    Ok(Sound::new(sample_rate, channels, packets, AnyDecoder::Ima(decoder)))
}

/// A file with one stream of codes.
fn stream<'a>(
    data: &'a [u8],
    sample_rate: usize,
    starts: &[Start],
    change: Change,
    layout: Layout,
) -> Result<Sound<'a>> {
    sound(sample_rate, data.chunks(2048).collect(), Decoder::new(starts, change, layout)?)
}

fn from(file: &[u8], start: usize) -> Result<&[u8]> {
    file.get(start..).ok_or(CUT_OFF)
}

/// The channels of a file that says it with a flag.
fn count(flag: usize) -> Result<usize> {
    match flag {
        0 | 1 => Ok(flag + 1),
        _ => Err(NO_FORMAT),
    }
}

/// A sample with 16 or 32 bits.
fn sample(data: &[u8], start: usize) -> Result<i32> {
    Ok(i32::from(number(data, start, 2)? as i16))
}

/// High Voltage Software: a format with a name and, in longer heads, the sample rate.
pub(super) fn read_alp(file: &[u8]) -> Result<Sound<'_>> {
    let size = number(file, 4, 4)?;
    let channels = usize::from(*file.get(15).ok_or(CUT_OFF)?);
    let sample_rate = if size >= 12 { number(file, 16, 4)? } else { 22050 };
    if !(1..=2).contains(&channels) || !file[8..].starts_with(b"ADPCM\0") {
        return Err(NO_FORMAT);
    }
    let data = from(file, size.saturating_add(8))?;
    stream(data, sample_rate, &[(0, 0); 2][..channels], Change::Simple, Layout::Bytes)
}

/// APM: the head of a WAV file, and how the channels start.
pub(super) fn read_apm(file: &[u8]) -> Result<Sound<'_>> {
    let channels = number(file, 2, 2)?;
    if !(1..=2).contains(&channels) || number(file, 14, 2)? != 4 {
        return Err(NO_FORMAT);
    }
    let start = |at| Ok((sample(file, at)?, number(file, at + 4, 4)?));
    // The last channel comes first
    let starts = [start(56)?, start(44)?];
    let data = from(file, 100)?;
    stream(data, number(file, 4, 4)?, &starts[..channels], Change::Parts, Layout::Bytes)
}

/// Cryo.
pub(super) fn read_apc(file: &[u8]) -> Result<Sound<'_>> {
    let starts = [(sample(file, 20)?, 0), (sample(file, 24)?, 0)];
    let channels = count(number(file, 28, 4)?)?;
    let data = from(file, 32)?;
    stream(data, number(file, 16, 4)?, &starts[..channels], Change::Parts, Layout::Codes)
}

/// Simon & Schuster Interactive.
pub(super) fn read_kvag(file: &[u8]) -> Result<Sound<'_>> {
    let size = number(file, 4, 4)?;
    let channels = count(number(file, 12, 2)?)?;
    let data = from(file, 14)?;
    let data = &data[..size.min(data.len())];
    stream(data, number(file, 8, 4)?, &[(0, 0); 2][..channels], Change::Parts, Layout::Codes)
}

/// Funcom: a line of text, and packets that start with a sample.
pub(super) fn read_iss(file: &[u8]) -> Result<Sound<'_>> {
    // The line has ten words, and a space after each one
    let spaces = file.iter().enumerate().filter(|(_, &byte)| byte == b' ');
    let end = spaces.map(|(i, _)| i).nth(9).ok_or(CUT_OFF)?;
    let text = std::str::from_utf8(&file[..end]).map_err(|_| NO_FORMAT)?;
    let mut words = text.split(' ').skip(1);
    let mut next = |skip| words.nth(skip).and_then(|word| word.parse().ok()).ok_or(NO_FORMAT);
    let (size, length): (usize, usize) = (next(0)?, next(1)?);
    let (flag, _unknown): (usize, usize) = (next(0)?, next(0)?);
    let divisor: usize = next(0)?;
    let channels = count(flag)?;
    if !(1..=44100).contains(&divisor) || size <= 4 * channels {
        return Err(NO_FORMAT);
    }
    let packets = file[end + 1..].chunks(size).collect();
    let decoder = Decoder::new(&[(0, 0); 2][..channels], Change::Parts, Layout::Funcom)?;
    Ok(Sound { length: length as u64, ..sound(44100 / divisor, packets, decoder)? })
}

/// SMJPEG videos, for games that Loki brought to Linux.
pub(super) fn read_smjpeg(file: &[u8]) -> Result<Sound<'_>> {
    let big = |at, size| {
        crate::chunks::Order::Big.field(file, at, size).map(|x| x as usize).ok_or(CUT_OFF)
    };
    let mut place = 16;
    let mut format = None;
    while let Some(name) = file.get(place..place + 4) {
        match name {
            b"HEND" => break,
            b"_SND" => format = Some((big(place + 8, 2)?, file.get(place + 10..place + 16))),
            _ => {}
        }
        place = place.saturating_add(8).saturating_add(big(place + 4, 4)?);
    }
    let (sample_rate, format) = format.ok_or(NO_SOUND)?;
    if format != Some(b"\x10\x01APCM") {
        return Err(DecodeError::Unsupported("this sound in an SMJPEG file"));
    }
    let mut packets = Vec::new();
    let mut rest = from(file, place.saturating_add(4))?;
    while rest.len() >= 12 && !rest.starts_with(b"DONE") {
        let size = u32::from_be_bytes([rest[8], rest[9], rest[10], rest[11]]) as usize;
        let (packet, after) = rest[12..].split_at(size.min(rest.len() - 12));
        if rest.starts_with(b"snd") {
            packets.push(packet);
        }
        rest = after;
    }
    sound(sample_rate, packets, Decoder::new(&[(0, 0)], Change::Parts, Layout::Smjpeg)?)
}

/// Radical Entertainment.
pub(super) fn read_radical(file: &[u8]) -> Result<Sound<'_>> {
    let channels = number(file, 8, 4)?;
    if file[4..].starts_with(b"RADP") && (1..=2).contains(&channels) {
        let packets = from(file, 2048)?.chunks(20 * channels * 16).collect();
        let decoder = Decoder::new(&[(0, 0); 2][..channels], Change::Parts, Layout::Radical)?;
        return sound(number(file, 16, 4)?, packets, decoder);
    }
    Err(DecodeError::Unsupported("this sound in an RSD file"))
}

/// 4X Movie. It has RIFF chunks, with lists for the tracks and for the time.
pub(super) fn read_4xm(file: &[u8], track: usize) -> Result<(usize, Sound<'_>)> {
    let mut formats = Vec::new();
    let mut packets = Vec::new();
    let mut rest = from(file, 12)?;
    while rest.len() >= 8 {
        let size = number(rest, 4, 4)?;
        let body = &rest[8..];
        let body = &body[..size.min(body.len())];
        match &rest[..4] {
            // These can have the wrong size, but all that is in them can be read one by one
            b"LIST" => {
                rest = &rest[12.min(rest.len())..];
                continue;
            }
            b"strk" if body.len() >= 40 => {
                let format = (number(body, 4, 4)?, number(body, 28, 4)?);
                formats.push((number(body, 0, 4)?, format, number(body, 32, 4)?));
            }
            b"snd_" if body.len() >= 8 => {
                let id = number(body, 0, 4)?;
                if formats.get(track).is_some_and(|format| format.0 == id) {
                    packets.push(&body[8..]);
                }
            }
            _ => {}
        }
        rest = rest.get(8 + body.len() + (size & 1)..).unwrap_or(&[]);
    }
    let &(_, (codec, channels), sample_rate) = formats.get(track).ok_or(NO_SOUND)?;
    if !(1..=2).contains(&channels) {
        return Err(NO_FORMAT);
    }
    let sound = match codec {
        0 => {
            let decoder = super::plain::Decoder::new(channels, super::plain::Encoding::Wide);
            Sound::new(sample_rate as u32, channels, packets, AnyDecoder::Plain(decoder))
        }
        1 => {
            let starts = &[(0, 0); 2][..channels];
            sound(sample_rate, packets, Decoder::new(starts, Change::Half, Layout::FourX)?)?
        }
        _ => return Err(DecodeError::Unsupported("this sound in a 4X movie")),
    };
    Ok((formats.len(), sound))
}

/// How a code becomes the change to the last sample.
#[derive(Clone, Copy, Debug)]
pub(super) enum Change {
    /// As the IMA describes it, with parts that are rounded on their own.
    Parts,
    /// Without the part that each code has.
    Simple,
    /// Half as much, with one rounding.
    Half,
}

/// Where the codes of the channels are.
#[derive(Clone, Copy, Debug)]
pub(super) enum Layout {
    /// The channels take turns after each code. The high half of a byte comes first.
    Codes,
    /// The channels take turns after each byte.
    Bytes,
    /// Packets with heads, where the sample is the first one of the packet.
    Funcom,
    /// Packets with a head that has the highest byte first.
    Smjpeg,
    /// Packets with the samples of all channels, then their steps, and then the codes of each channel.
    FourX,
    /// Packets with 16 bytes for each channel. The step is before the sample.
    Radical,
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    states: Vec<State>,
    change: Change,
    layout: Layout,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct State {
    last: i32,
    step: usize,
}

impl State {
    pub fn new((last, step): Start) -> Result<Self> {
        if step < STEPS.len() {
            Ok(State { last, step })
        } else {
            Err(DAMAGED)
        }
    }

    pub fn next(&mut self, code: u8, change: Change) -> i32 {
        let step = STEPS[self.step];
        let size = i32::from(code & 7);
        let change = match change {
            Change::Parts => {
                let parts = (0..3).filter(|i| size >> i & 1 == 1).map(|i| step >> (2 - i));
                (step >> 3) + parts.sum::<i32>()
            }
            Change::Simple => (step * size) >> 2,
            Change::Half => (step * (2 * size + 1)) >> 4,
        };
        self.last = limit(if code & 8 == 0 { self.last + change } else { self.last - change });
        let growth = [-1, -1, -1, -1, 2, 4, 6, 8][size as usize];
        self.step = self.step.saturating_add_signed(growth).min(STEPS.len() - 1);
        self.last
    }
}

impl Decoder {
    fn new(starts: &[Start], change: Change, layout: Layout) -> Result<Self> {
        let states = starts.iter().map(|&start| State::new(start)).collect::<Result<_>>()?;
        Ok(Decoder { states, change, layout })
    }

    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        let count = self.states.len();
        let mut output = vec![Vec::new(); count];
        let high = |&byte: &u8| [byte >> 4, byte & 15];
        let low = |&byte: &u8| [byte & 15, byte >> 4];
        let change = self.change;
        let states = self.states.iter_mut().zip(&mut output).enumerate();
        match self.layout {
            Layout::Codes | Layout::Smjpeg => {
                let codes = match self.layout {
                    Layout::Smjpeg => {
                        let (&[a, b, step, _], codes) =
                            packet.split_first_chunk().ok_or(DAMAGED)?;
                        let last = i16::from_be_bytes([a, b]).into();
                        self.states[0] = State::new((last, step.into()))?;
                        codes
                    }
                    _ => packet,
                };
                for (i, code) in codes.iter().flat_map(high).enumerate() {
                    output[i % count].push(self.states[i % count].next(code, change));
                }
            }
            Layout::Bytes => {
                for (i, (state, output)) in states {
                    let codes = packet.iter().skip(i).step_by(count).flat_map(high);
                    output.extend(codes.map(|code| state.next(code, change)));
                }
            }
            Layout::Funcom => {
                let (head, codes) = packet.split_at_checked(4 * count).ok_or(DAMAGED)?;
                for (i, (state, output)) in states {
                    *state = State::new((sample(head, 4 * i)?, head[4 * i + 2].into()))?;
                    output.push(state.last);
                    // Two channels share each byte, and the first one has the high half
                    let codes = codes.iter().flat_map(if count == 1 { low } else { high });
                    let codes = codes.skip(i).step_by(count);
                    output.extend(codes.map(|code| state.next(code, change)));
                }
            }
            Layout::FourX => {
                let (head, codes) = packet.split_at_checked(4 * count).ok_or(DAMAGED)?;
                let size = codes.len() / count;
                for (i, (state, output)) in states {
                    let step = number(head, 2 * (count + i), 2)?;
                    *state = State::new((sample(head, 2 * i)?, step))?;
                    let codes = codes[i * size..][..size].iter().flat_map(low);
                    output.extend(codes.map(|code| state.next(code, change)));
                }
            }
            Layout::Radical => {
                for (i, (state, output)) in states {
                    for block in packet.chunks_exact(20 * count) {
                        let (head, codes) = block.split_at(4 * count);
                        *state = State::new((sample(head, 4 * i + 2)?, number(head, 4 * i, 2)?))?;
                        let codes = codes.iter().skip(i).step_by(count).flat_map(low);
                        output.extend(codes.map(|code| state.next(code, change)));
                    }
                }
            }
        }
        // Packets that are cut off can have more for the first channel
        let length = output[count - 1].len();
        output.iter_mut().for_each(|channel| channel.truncate(length));
        Ok(output)
    }
}
