//! LC3, the format of Bluetooth LE Audio, with the additions of LC3plus.
//!
//! [`Lc3File`] is for `.lc3` files. Packets from Bluetooth and other containers, which do not tell what kind
//! of sound they have, are decoded by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.lc3")?;
//! let lc3 = audio_tracer::lc3::Lc3File::new(&file)?;
//! println!("{} Hz, {:?}", lc3.sample_rate(), lc3.speakers());
//! for frame in lc3.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod bits;
mod lines;
mod repeat;
mod shape;
mod tables;
mod windows;

use crate::chunks::Order;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use bits::Bits;
use repeat::{Repeater, Repetition};
use shape::{Loudness, Times};

const DAMAGED: DecodeError = DecodeError::Invalid("an LC3 packet is damaged");

/// How long packets are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Length {
    /// 2.5 milliseconds, which is only in LC3plus.
    Ms2_5,
    /// 5 milliseconds, which is only in LC3plus.
    Ms5,
    /// 7.5 milliseconds.
    Ms7_5,
    /// 10 milliseconds.
    Ms10,
}

/// The places of the length and the rate in tables.
#[derive(Clone, Copy, Debug)]
struct Kind {
    length: usize,
    /// 8, 16, 24, 32 and 48 kHz, and then 48 and 96 kHz with a high resolution.
    rate: usize,
}

/// What the sample rates of the tables are.
const RATES: [usize; 7] = [8000, 16000, 24000, 32000, 48000, 48000, 96000];

impl Kind {
    fn is_high(self) -> bool {
        self.rate > 4
    }

    /// The samples in this many microseconds.
    fn samples_of(self, time: usize) -> usize {
        RATES[self.rate] / 100 * time / 10_000
    }

    /// The samples of a packet.
    fn samples(self) -> usize {
        self.samples_of(2_500 * (1 + self.length))
    }

    /// The lines that can have sound in a packet.
    fn lines(self) -> usize {
        self.lines_up_to(self.rate)
    }

    /// The same for a lower rate. There is no sound above 20 kHz.
    fn lines_up_to(self, rate: usize) -> usize {
        [20, 40, 60, 80, 100, 120, 240][rate] * (1 + self.length)
    }

    fn overlap(self) -> usize {
        self.samples() / 2 + self.samples_of(if self.length == 2 { 2_000 } else { 1_250 })
    }

    /// The bytes that a packet can have.
    fn bytes(self) -> std::ops::RangeInclusive<usize> {
        20..=match self.length {
            _ if !self.is_high() => 400,
            0 => 210,
            1 => 375,
            _ => 625,
        }
    }
}

/// Decodes LC3 packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    kind: Kind,
    length: Length,
    sample_rate: u32,
    speakers: Vec<Speaker>,
    window: Vec<f32>,
    transform: Dct4,
    channels: Vec<Channel>,
}

/// What is kept of a channel.
#[derive(Clone, Debug)]
struct Channel {
    /// The end of the last packet, which fades out.
    overlap: Vec<f32>,
    repeater: Repeater,
    /// The lines of the last good packet, and how loud they are if the next one is lost.
    lines: Vec<f32>,
    loudness: f32,
    lost: u32,
    seed: u16,
}

impl Channel {
    fn new(kind: Kind) -> Self {
        Channel {
            overlap: vec![0.0; kind.overlap()],
            repeater: Repeater::new(kind),
            lines: vec![0.0; kind.lines()],
            loudness: 1.0,
            lost: 0,
            seed: 24607,
        }
    }
}

/// What is in a packet for one channel.
struct Packet {
    lines: Vec<f32>,
    repetition: Option<Repetition>,
    bytes: usize,
}

impl Decoder {
    /// Makes a decoder. The sample rate is 8000, 16000, 24000, 32000, 44100 or 48000. The high resolution of
    /// LC3plus is for 48000 and 96000, and there are no packets with 7.5 milliseconds for it.
    ///
    /// Packets with 44100 are like those with 48000 and thus a little longer.
    pub fn new(
        length: Length,
        sample_rate: u32,
        high_resolution: bool,
        channels: usize,
    ) -> Result<Self> {
        let rate = match (sample_rate, high_resolution) {
            (8000, false) => 0,
            (16000, false) => 1,
            (24000, false) => 2,
            (32000, false) => 3,
            (44100 | 48000, false) => 4,
            (48000, true) if length != Length::Ms7_5 => 5,
            (96000, true) if length != Length::Ms7_5 => 6,
            _ => return Err(DecodeError::Unsupported("LC3 with this sample rate")),
        };
        if !(1..=64).contains(&channels) {
            return Err(DecodeError::Invalid("LC3 has no channels"));
        }
        let kind = Kind { length: length as usize, rate };
        Ok(Decoder {
            kind,
            length,
            sample_rate,
            speakers: Speaker::usual(channels),
            window: windows::window(kind),
            transform: Dct4::new(kind.samples()),
            channels: vec![Channel::new(kind); channels],
        })
    }

    /// How long packets are.
    pub fn length(&self) -> Length {
        self.length
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The samples at the start of a stream that were not in the sound before it was compressed.
    pub fn delay(&self) -> usize {
        2 * self.kind.overlap() - self.kind.samples()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.channels.fill(Channel::new(self.kind));
    }

    /// Decodes a packet, in which the channels come one after the other with the same size. If that is not
    /// possible, the first channels have one byte more.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let channels = self.channels.len();
        let mut rest = packet;
        let mut packets = Vec::with_capacity(channels);
        for i in 0..channels {
            let size = packet.len() / channels + usize::from(i < packet.len() % channels);
            let (data, next) = rest.split_at(size);
            rest = next;
            packets.push(Some(self.read(data)?));
        }
        Ok(self.finish(&packets))
    }

    /// Makes up the sound of a packet that got lost, from the last one.
    pub fn conceal(&mut self) -> Frame {
        let packets: Vec<_> = self.channels.iter().map(|_| None).collect();
        self.finish(&packets)
    }

    fn read(&self, data: &[u8]) -> Result<Packet> {
        let kind = self.kind;
        if !kind.bytes().contains(&data.len()) {
            return Err(DecodeError::Invalid("an LC3 packet has the wrong size"));
        }
        let mut bits = Bits::new(data);
        let size = [0, 1, 2, 2, 3, 0, 0][kind.rate];
        let width = if size == 0 { kind.rate } else { bits.number(size) };
        if width > kind.rate {
            return Err(DAMAGED);
        }
        let end = kind.lines_up_to(width.min(4));
        let header = lines::Header::read(&mut bits, kind)?;
        let times = Times::read(&mut bits, kind, width, data.len())?;
        let has_repetition = bits.flag();
        let loudness = Loudness::read(&mut bits)?;
        let repetition = has_repetition.then(|| Repetition::read(&mut bits));
        let mut lines = lines::read(&mut bits, kind, &header, data.len(), end)?;
        if !bits.is_fine() {
            return Err(DAMAGED);
        }
        times.apply(kind, &mut lines, end);
        loudness.apply(kind, &mut lines);
        Ok(Packet { lines, repetition, bytes: data.len() })
    }

    fn finish(&mut self, packets: &[Option<Packet>]) -> Frame {
        let kind = self.kind;
        let samples = kind.samples();
        let mut sounds = Vec::with_capacity(packets.len());
        for (packet, channel) in packets.iter().zip(&mut self.channels) {
            let mut lines = channel.next_lines(packet.as_ref());
            lines.resize(samples, 0.0);
            self.transform.run(&mut lines);
            let factor = (2.0 / samples as f32).sqrt() / 32768.0;
            lines.iter_mut().for_each(|line| *line *= factor);

            // The transform has each sample twice, with other signs
            let half = samples / 2;
            let skip = samples - kind.overlap();
            let block = (skip..2 * samples).zip(self.window.iter().rev()).map(|(i, factor)| {
                factor
                    * match i {
                        i if i < half => lines[half + i],
                        i if i < 3 * half => -lines[3 * half - 1 - i],
                        i => -lines[i - 3 * half],
                    }
            });
            let mut sound: Vec<f32> = block.collect();
            for (sample, old) in sound.iter_mut().zip(&channel.overlap) {
                *sample += old;
            }
            channel.overlap = sound.split_off(samples);
            channel.overlap.resize(kind.overlap(), 0.0);
            if !kind.is_high() {
                let (repetition, bytes) =
                    packet.as_ref().map_or((None, 0), |p| (p.repetition.as_ref(), p.bytes));
                channel.repeater.apply(kind, repetition, bytes, &mut sound);
            }
            sounds.push(sound);
        }
        Frame::new(self.sample_rate, &self.speakers, sounds)
    }
}

impl Channel {
    /// The lines of a packet, or the ones from before with other signs.
    fn next_lines(&mut self, packet: Option<&Packet>) -> Vec<f32> {
        if let Some(packet) = packet {
            self.lines.copy_from_slice(&packet.lines);
            (self.lost, self.loudness) = (0, 1.0);
            return packet.lines.clone();
        }
        self.lost += 1;
        self.loudness *= match self.lost {
            ..4 => 1.0,
            4..8 => 0.9,
            _ => 0.85,
        };
        let random = |line: &f32| {
            self.seed = self.seed.wrapping_mul(12821).wrapping_add(16831);
            self.loudness * if self.seed >> 15 == 1 { -line } else { *line }
        };
        self.lines.iter().map(random).collect()
    }
}

/// An `.lc3` file in memory, as the tools of liblc3 write it.
#[derive(Clone, Debug)]
pub struct Lc3File<'a> {
    packets: &'a [u8],
    decoder: Decoder,
    samples: u64,
}

impl<'a> Lc3File<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let field = |start| Order::Little.field(file, start, 2);
        let invalid = DecodeError::Invalid("this is not an LC3 file");
        let (Some(0xcc1c), Some(size @ 18..)) = (field(0), field(2)) else {
            return Err(invalid);
        };
        let packets = file.get(size as usize..).ok_or(invalid)?;
        let field = |start| field(start).unwrap_or(0);
        if field(12) != 0 {
            return Err(DecodeError::Unsupported("LC3 with error protection"));
        }
        let length = match field(10) {
            250 => Length::Ms2_5,
            500 => Length::Ms5,
            750 => Length::Ms7_5,
            1000 => Length::Ms10,
            _ => return Err(DecodeError::Unsupported("LC3 with this packet length")),
        };
        let high_resolution = size >= 20 && field(18) != 0;
        let rate = 100 * field(4) as u32;
        let decoder = Decoder::new(length, rate, high_resolution, field(8) as usize)?;
        Ok(Lc3File { packets, decoder, samples: field(14) | field(16) << 16 })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// The samples of each channel in the whole file.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Decodes the file from the start. After an error it goes on with the next packet.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let Lc3File { mut packets, mut decoder, mut samples } = self.clone();
        let mut skip = decoder.delay();
        std::iter::from_fn(move || {
            let size = Order::Little.field(packets, 0, 2).filter(|_| samples > 0)? as usize;
            let packet = &packets[2..];
            let Some((packet, rest)) = packet.split_at_checked(size) else {
                packets = &[];
                return Some(Err(DecodeError::Invalid("the last LC3 packet is cut off")));
            };
            packets = rest;
            let result = if size == 0 { Ok(decoder.conceal()) } else { decoder.decode(packet) };
            // The samples of a damaged packet are missing, but still count
            let length = decoder.kind.samples();
            let start = std::mem::take(&mut skip);
            let end = length.min(start + samples.min(length as u64) as usize);
            samples -= (end - start) as u64;
            Some(result.map(|mut frame| {
                frame.trim(start, end);
                frame
            }))
        })
    }
}
