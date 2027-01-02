//! Speex, a format for voices from before Opus.
//!
//! [`SpeexFile`] is for Ogg files, mostly with the ending `.spx`. Packets from other containers, such as
//! FLV, are decoded by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.spx")?;
//! let speex = audio_tracer::speex::SpeexFile::new(&file)?;
//! println!("{} Hz, {:?}", speex.sample_rate(), speex.speakers());
//! for frame in speex.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

// Speex is based on libspeex, which has its own license, see LICENSE-SPEEX.

mod filters;
mod layer;
mod narrow;
mod tables;

use crate::bits::BitReader;
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::ogg::OggReader;
use layer::Layer;
use narrow::Narrow;

/// What a band gives to the one above.
struct Low {
    sound: Vec<f32>,
    /// What was added to the sound before the filter. The band above can copy it.
    added: Vec<f32>,
    /// How loud each part was before the filter.
    loudness: [f32; filters::PARTS],
    /// How loud the filter of each part makes the highest sounds.
    response: [f32; filters::PARTS],
}

/// How wide the sound is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Band {
    /// Up to 4 kHz, with 8000 samples per second.
    Narrow,
    /// Up to 8 kHz, with 16000 samples per second.
    Wide,
    /// Up to 16 kHz, with 32000 samples per second.
    UltraWide,
}

impl Band {
    fn sample_rate(self) -> u32 {
        8000 << self as u32
    }

    /// The samples of a frame, which takes 20 milliseconds.
    fn frame(self) -> usize {
        160 << self as u32
    }
}

/// How loud a sound in the middle is in two speakers.
#[derive(Clone, Debug)]
struct Sides {
    balance: f32,
    ratio: f32,
    /// The gains change slowly.
    gains: [f32; 2],
}

/// Decodes Speex packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    band: Band,
    sample_rate: u32,
    speakers: Vec<Speaker>,
    /// The most frames in a packet.
    frames: usize,
    narrow: Narrow,
    layers: Vec<Layer>,
    sides: Sides,
}

impl Decoder {
    /// For packets without a header, as in FLV files. They have one channel.
    pub fn new(band: Band) -> Self {
        let layers = [Layer::new(40, 0.9), Layer::new(80, 0.7)];
        Decoder {
            band,
            sample_rate: band.sample_rate(),
            speakers: vec![Speaker::FrontCenter],
            frames: usize::MAX,
            narrow: Narrow::new(band != Band::Narrow),
            layers: layers.into_iter().take(band as usize).collect(),
            sides: Sides { balance: 1.0, ratio: 0.5, gains: [1.0; 2] },
        }
    }

    /// Takes the header, which is the first packet of an Ogg file. Other containers can have it too.
    pub fn with_header(header: &[u8]) -> Result<Self> {
        let field = |start| Order::Little.field(header, start, 4).map(|value| value as u32);
        let (Some(channels), Some(frames), true) =
            (field(48), field(64), header.starts_with(b"Speex   "))
        else {
            return Err(DecodeError::Invalid("this is not Speex"));
        };
        let band = match field(40) {
            Some(0) => Band::Narrow,
            Some(1) => Band::Wide,
            Some(2) => Band::UltraWide,
            _ => return Err(DecodeError::Invalid("unknown Speex mode")),
        };
        let mut decoder = Decoder::new(band);
        decoder.speakers = match channels {
            1 => vec![Speaker::FrontCenter],
            2 => vec![Speaker::FrontLeft, Speaker::FrontRight],
            _ => return Err(DecodeError::Invalid("Speex has one or two channels")),
        };
        decoder.frames = frames.max(1) as usize;
        // Some files have another rate than the usual one of the mode.
        decoder.sample_rate =
            field(36).filter(|rate| (1..=192_000).contains(rate)).unwrap_or(band.sample_rate());
        Ok(decoder)
    }

    /// How wide the sound is.
    pub fn band(&self) -> Band {
        self.band
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Forgets the packets before. Call it after a jump to another place.
    pub fn reset(&mut self) {
        let fresh = Decoder::new(self.band);
        (self.narrow, self.layers, self.sides) = (fresh.narrow, fresh.layers, fresh.sides);
    }

    /// Decodes a packet, which can have several frames with 20 milliseconds each.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let mut bits = BitReader::new(packet);
        let mut sound = vec![Vec::new(); self.speakers.len()];
        for _ in 0..self.frames {
            let Some(mode) = self.find_frame(&mut bits)? else { break };
            let mut low = self.narrow.decode(mode, &mut bits)?;
            for layer in &mut self.layers {
                low = layer.decode(&low, self.narrow.has_pause, &mut bits)?;
            }
            self.add(low.sound, &mut sound);
        }
        Ok(Frame::new(self.sample_rate, &self.speakers, sound))
    }

    /// Makes up the 20 milliseconds of a frame that is missing, from the sound before.
    pub fn conceal(&mut self) -> Frame {
        let mut low = self.narrow.conceal();
        for layer in &mut self.layers {
            low = layer.conceal(&low, self.narrow.has_pause);
        }
        let mut sound = vec![Vec::new(); self.speakers.len()];
        self.add(low.sound, &mut sound);
        Frame::new(self.sample_rate, &self.speakers, sound)
    }

    /// Goes to the next frame and gives its mode. There is none at the end of a packet.
    fn find_frame(&mut self, bits: &mut BitReader) -> Result<Option<usize>> {
        let mut layers = 0;
        loop {
            if bits.remaining() < 5 {
                return Ok(None);
            }
            if bits.flag()? {
                // A band above that this decoder does not have.
                const SIZES: [usize; 5] = [4, 36, 112, 192, 352];
                let size = SIZES.get(bits.size(3)?).filter(|_| layers < 2);
                let size = size.ok_or(DecodeError::Invalid("unknown Speex mode"))?;
                if bits.skip(size - 4).is_err() {
                    return Ok(None);
                }
                layers += 1;
                continue;
            }
            layers = 0;
            match bits.size(4)? {
                15 => return Ok(None),
                14 => match bits.bits(4)? {
                    9 => {
                        let sign = if bits.flag()? { -1.0 } else { 1.0 };
                        self.sides.balance = (sign * 0.25 * bits.bits(5)? as f32).exp();
                        self.sides.ratio = [0.25, 0.315, 0.397, 0.5][bits.size(2)?];
                    }
                    // Messages for the program.
                    kind => bits.skip([1, 4, 4, 4, 8, 16, 32, 64][kind as usize / 2])?,
                },
                13 => {
                    let size = bits.size(4)?;
                    bits.skip(5 + 8 * size)?;
                }
                mode => return Ok(Some(mode)),
            }
        }
    }

    /// Adds a frame to the sound of each channel.
    fn add(&mut self, mut frame: Vec<f32>, sound: &mut [Vec<f32>]) {
        frame.iter_mut().for_each(|sample| *sample /= 32768.0);
        let [left, right] = sound else {
            sound[0].append(&mut frame);
            return;
        };
        let sides = &mut self.sides;
        let right_gain = 1.0 / (sides.ratio * (1.0 + sides.balance)).sqrt();
        let left_gain = sides.balance.sqrt() * right_gain;
        // libspeex does this from the end to the start, so that the gains do not fit from one frame to the
        // next. The sound is still meant to be like that.
        let start = left.len();
        for sample in frame.into_iter().rev() {
            sides.gains[0] = 0.98 * sides.gains[0] + 0.02 * left_gain;
            sides.gains[1] = 0.98 * sides.gains[1] + 0.02 * right_gain;
            left.push(sides.gains[0] * sample);
            right.push(sides.gains[1] * sample);
        }
        left[start..].reverse();
        right[start..].reverse();
    }
}

/// An Ogg file with Speex in memory. If it has other streams as well, they are left out.
#[derive(Clone, Debug)]
pub struct SpeexFile<'a> {
    /// The packets after the headers.
    reader: OggReader<'a>,
    stream: u32,
    decoder: Decoder,
    /// The samples at the start that are left out.
    skip: usize,
}

impl<'a> SpeexFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let mut reader = OggReader::new(file);
        let none = DecodeError::Invalid("this file has no Speex");
        let header = loop {
            let packet = reader.next().ok_or(none)??;
            if packet.data.starts_with(b"Speex   ") {
                break packet;
            }
        };
        let decoder = Decoder::with_header(&header.data)?;
        let stream = header.stream;
        // The next packet has the tags. There can be more.
        let more = Order::Little.field(&header.data, 68, 4).unwrap_or(0);
        let mut left = 1 + more.min(1000);
        while left > 0 {
            let Some(packet) = reader.next() else { break };
            left -= u64::from(packet?.stream == stream);
        }

        // The position at the end of the first page tells where the sound starts.
        let mut skip = 0;
        let length = decoder.packet_length();
        let mut total = 0;
        for packet in reader.clone().flatten().filter(|packet| packet.stream == stream).take(300) {
            total += length;
            if let Some(position) = packet.position {
                let extra = (total as u64).saturating_sub(position) as usize;
                if extra > 0 && !packet.last {
                    skip = extra + decoder.delay();
                }
                break;
            }
        }
        Ok(SpeexFile { reader, stream, decoder, skip })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// Decodes the file from the start. After an error it goes on with the next packet.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let SpeexFile { reader, stream, mut decoder, mut skip } = self.clone();
        let mut last_position = 0;
        let mut page = 0;
        reader.filter(move |packet| !matches!(packet, Ok(packet) if packet.stream != stream)).map(
            move |packet| {
                let packet = packet?;
                page += decoder.packet_length() as u64;
                let mut cut = 0;
                if let Some(position) = packet.position {
                    if packet.last {
                        let extra = page.saturating_sub(position.saturating_sub(last_position));
                        cut = (extra as usize).saturating_sub(decoder.delay());
                    }
                    (last_position, page) = (position, 0);
                }
                let mut frame = decoder.decode(&packet.data)?;
                let start = skip.min(frame.len());
                skip -= start;
                frame.trim(start, frame.len().saturating_sub(cut).max(start));
                Ok(frame)
            },
        )
    }
}

impl Decoder {
    /// The samples of a packet in an Ogg file.
    fn packet_length(&self) -> usize {
        self.frames.min(1000) * self.band.frame()
    }

    /// How late the sound comes out.
    fn delay(&self) -> usize {
        self.band.frame() / 4
    }
}
