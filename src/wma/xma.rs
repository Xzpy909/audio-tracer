//! XMA: WMA Professional for the Xbox 360, with short frames and other packets. A sound with more
//! than two channels has a stream for each pair of them.

use super::{pro, Format, Sound};
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use std::collections::VecDeque;

/// The size of a packet.
pub(super) const PACKET: usize = 2048;
/// More streams than this do not exist, even for sounds with many languages.
const MOST_STREAMS: usize = 32;

const CUT_OFF: DecodeError = DecodeError::Invalid("the settings of XMA are cut off");
const NOT_POSSIBLE: DecodeError = DecodeError::Invalid("the settings of XMA are not possible");

/// What a file says about its sound.
pub(super) struct Settings {
    pub sample_rate: u32,
    /// The speakers as bits, or 0.
    pub mask: u32,
    /// How many channels each stream has, which is 1 or 2.
    pub streams: Vec<usize>,
    /// Blocks have this many packets, or 0 if there are none.
    block: usize,
}

impl Settings {
    /// Reads the settings of XMA1 or XMA2 that have the form of a `WAVEFORMATEX`.
    pub fn read(format: &[u8]) -> Result<Self> {
        let field = |start, size| {
            Order::Little.field(format, start, size).map(|number| number as usize).ok_or(CUT_OFF)
        };
        if field(0, 2)? == 0x165 {
            let count = field(8, 2)?;
            let streams =
                (0..count.min(MOST_STREAMS + 1)).map(|stream| field(12 + 20 * stream + 17, 1));
            let streams = streams.collect::<Result<_>>()?;
            return Settings { sample_rate: field(16, 4)? as u32, mask: 0, streams, block: 0 }
                .checked();
        }
        let (channels, count) = (field(2, 2)?, field(18, 2)?);
        // Only the last stream can have one channel.
        let streams = (0..count.min(MOST_STREAMS + 1))
            .map(|stream| channels.saturating_sub(2 * stream).min(2))
            .collect::<Vec<_>>();
        if streams.iter().sum::<usize>() != channels {
            return Err(NOT_POSSIBLE);
        }
        Settings {
            sample_rate: field(4, 4)? as u32,
            mask: field(20, 4)? as u32,
            streams,
            block: field(28, 4)? / PACKET,
        }
        .checked()
    }

    /// Reads the settings of XMA2 in their own form, which older files have.
    pub fn read_own(format: &[u8]) -> Result<Self> {
        let field = |start, size| {
            Order::Big.field(format, start, size).map(|number| number as usize).ok_or(CUT_OFF)
        };
        let (block, start) = match field(0, 1)? {
            3 => (16, 32),
            4 => (24, 40),
            _ => return Err(DecodeError::Unsupported("this version of XMA2")),
        };
        let count = field(1, 1)?;
        let streams = (0..count).map(|stream| field(start + 4 * stream, 1));
        Settings {
            sample_rate: field(12, 4)? as u32,
            mask: 0,
            streams: streams.collect::<Result<_>>()?,
            block: field(block, 4)? / PACKET,
        }
        .checked()
    }

    fn checked(self) -> Result<Self> {
        let is_possible = self.sample_rate > 0
            && (1..=MOST_STREAMS).contains(&self.streams.len())
            && self.streams.iter().all(|channels| (1..=2).contains(channels));
        if is_possible {
            Ok(self)
        } else {
            Err(NOT_POSSIBLE)
        }
    }

    pub fn channels(&self) -> usize {
        self.streams.iter().sum()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    streams: Vec<Stream>,
    /// Blocks have this many packets, or 0 if there are none.
    block: usize,
    /// The number of the next packet.
    packet: usize,
}

#[derive(Clone, Debug)]
struct Stream {
    decoder: pro::Decoder,
    /// The number of its next packet.
    next: usize,
    /// What the other streams do not have yet.
    ready: VecDeque<Result<Vec<Vec<f32>>>>,
}

impl Decoder {
    pub fn new(settings: &Settings) -> Result<Self> {
        let stream = |(next, &channels)| {
            // These are always the same.
            let mut extra = [0; 18];
            extra[0] = 16;
            let format = Format {
                code: 0x162,
                channels,
                // The console only knows these. Other sounds were made for the next one.
                sample_rate: match settings.sample_rate {
                    ..=24000 => 24000,
                    24001..=32000 => 32000,
                    32001..=44100 => 44100,
                    _ => 48000,
                },
                bytes_per_second: 0,
                block: PACKET,
                extra: &extra,
            };
            let decoder = pro::Decoder::new_xma(&format)?;
            Ok(Stream { decoder, next, ready: VecDeque::new() })
        };
        let streams = settings.streams.iter().enumerate().map(stream).collect::<Result<_>>()?;
        Ok(Decoder { streams, block: settings.block, packet: 0 })
    }

    pub fn reset(&mut self) {
        self.packet = 0;
        for (next, stream) in self.streams.iter_mut().enumerate() {
            stream.decoder.reset();
            stream.next = next;
            stream.ready.clear();
        }
    }

    pub fn decode(&mut self, packet: &[u8], sound: &mut Sound) {
        let number = self.packet;
        self.packet += 1;
        if self.block > 0 && number.is_multiple_of(self.block) {
            // A block starts with one packet of each stream.
            for (i, stream) in self.streams.iter_mut().enumerate() {
                stream.next = number + i;
            }
        }
        let stream = self.streams.iter_mut().find(|stream| stream.next == number);
        let Some(stream) = stream else { return };
        // The last byte of the start says how many packets of other streams follow.
        stream.next = number + 1 + usize::from(packet.get(3).copied().unwrap_or(0));
        let mut new = Vec::new();
        stream.decoder.decode(packet, &mut new);
        stream.ready.extend(new);
        self.join(sound);
    }

    pub fn finish(&mut self, sound: &mut Sound) {
        for stream in &mut self.streams {
            let mut new = Vec::new();
            stream.decoder.finish(&mut new);
            stream.ready.extend(new);
        }
        self.join(sound);
    }

    /// Puts the channels of all streams together as far as there are some.
    fn join(&mut self, sound: &mut Sound) {
        while self.streams.iter().all(|stream| !stream.ready.is_empty()) {
            let parts = self.streams.iter_mut().filter_map(|stream| stream.ready.pop_front());
            // All are taken out, also after an error.
            let parts: Vec<_> = parts.collect();
            let joined: Result<Vec<_>> = parts.into_iter().collect();
            sound.push(joined.map(|parts| {
                let mut channels: Vec<Vec<f32>> = parts.into_iter().flatten().collect();
                let length = channels.iter().map(Vec::len).min().unwrap_or(0);
                channels.iter_mut().for_each(|channel| channel.truncate(length));
                channels
            }));
        }
    }
}
