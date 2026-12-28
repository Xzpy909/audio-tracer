//! Windows Media Audio, usually in files with the ending `.wma`. This decodes WMA Standard
//! (versions 1 and 2), WMA Professional and WMA Lossless.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.wma")?;
//! let wma = audio_tracer::wma::WmaFile::new(&file)?;
//! for frame in wma.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod frames;
mod joined;
mod layout;
mod lossless;
mod pro;
mod standard;
mod steps;
mod transform;

use crate::asf::AsfFile;
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// The settings of a sound, as they are in WAV files too.
struct Format<'a> {
    code: u16,
    channels: usize,
    sample_rate: u32,
    bytes_per_second: u32,
    /// The size of a packet.
    block: usize,
    /// What is only for this kind of sound.
    extra: &'a [u8],
}

impl<'a> Format<'a> {
    fn read(format: &'a [u8]) -> Result<Self> {
        let field = |start, size| Order::Little.field(format, start, size);
        let cut_off = DecodeError::Invalid("the settings of WMA are cut off");
        let all = (|| {
            let extra = format.get(18..).unwrap_or(&[]);
            let size = field(16, 2).unwrap_or(0) as usize;
            Some(Format {
                code: field(0, 2)? as u16,
                channels: field(2, 2)? as usize,
                sample_rate: field(4, 4)? as u32,
                bytes_per_second: field(8, 4)? as u32,
                block: field(12, 2)? as usize,
                extra: &extra[..size.min(extra.len())],
            })
        })();
        let all = all.ok_or(cut_off)?;
        if all.channels == 0 || all.sample_rate == 0 || all.block == 0 {
            return Err(DecodeError::Invalid("the settings of WMA are not possible"));
        }
        Ok(all)
    }

    /// Reads a number from the part that is only for this kind of sound.
    fn extra(&self, start: usize, size: usize) -> Result<u32> {
        let number = Order::Little.field(self.extra, start, size);
        number
            .map(|number| number as u32)
            .ok_or(DecodeError::Invalid("the settings of WMA are cut off"))
    }
}

/// Decodes the packets of WMA.
#[derive(Clone, Debug)]
pub struct Decoder {
    kind: Kind,
    block: usize,
    sample_rate: u32,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
}

#[derive(Clone, Debug)]
enum Kind {
    Standard(Box<standard::Decoder>),
    Pro(Box<pro::Decoder>),
    Lossless(Box<lossless::Decoder>),
}

/// The channels of each frame that a packet completes.
type Sound = Vec<Result<Vec<Vec<f32>>>>;

impl Decoder {
    /// Makes a decoder from the settings of a stream. They are what Windows calls a
    /// `WAVEFORMATEX`. Files have them in this form, also the ones with the endings `.mkv` and
    /// `.avi`.
    pub fn new(format: &[u8]) -> Result<Self> {
        let format = Format::read(format)?;
        let mut stored = Speaker::usual(format.channels);
        let kind = match format.code {
            0x160 | 0x161 => Kind::Standard(Box::new(standard::Decoder::new(&format)?)),
            0x162 => {
                stored = Speaker::named(format.extra(2, 4)?, format.channels);
                Kind::Pro(Box::new(pro::Decoder::new(&format)?))
            }
            0x163 => {
                stored = Speaker::named(format.extra(2, 4)?, format.channels);
                Kind::Lossless(Box::new(lossless::Decoder::new(&format)?))
            }
            0x00a | 0x00b => return Err(DecodeError::Unsupported("WMA Voice")),
            _ => return Err(DecodeError::Unsupported("a sound that is not WMA")),
        };
        let Format { block, sample_rate, .. } = format;
        let speakers = Speaker::sorted(&stored);
        Ok(Decoder { kind, block, sample_rate, stored, speakers })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// How many samples at the start of a stream are not part of the sound. [`WmaFile`] leaves them
    /// out, but this decoder gives them.
    pub fn delay(&self) -> usize {
        match &self.kind {
            Kind::Standard(decoder) => decoder.delay(),
            // The frames say themselves what is not part of the sound.
            Kind::Pro(_) | Kind::Lossless(_) => 0,
        }
    }

    /// Forgets the packets before. Call this after a jump to another place. WMA Lossless then gives
    /// errors up to the next place where decoding can start.
    pub fn reset(&mut self) {
        match &mut self.kind {
            Kind::Standard(decoder) => decoder.reset(),
            Kind::Pro(decoder) => decoder.reset(),
            Kind::Lossless(decoder) => decoder.reset(),
        }
    }

    /// Decodes a packet. A packet can have some frames or none, because a frame can go on in the
    /// next packet.
    pub fn decode(&mut self, packet: &[u8]) -> Vec<Result<Frame>> {
        let mut sound = Vec::new();
        for block in packet.chunks(self.block) {
            match &mut self.kind {
                Kind::Standard(decoder) => decoder.decode(block, &mut sound),
                Kind::Pro(decoder) => decoder.decode(block, &mut sound),
                Kind::Lossless(decoder) => decoder.decode(block, &mut sound),
            }
        }
        self.frames(sound)
    }

    /// Decodes what is left after the last packet.
    pub fn finish(&mut self) -> Vec<Result<Frame>> {
        let mut sound = Vec::new();
        match &mut self.kind {
            Kind::Standard(decoder) => decoder.finish(&mut sound),
            Kind::Pro(decoder) => decoder.finish(&mut sound),
            Kind::Lossless(decoder) => decoder.finish(&mut sound),
        }
        self.reset();
        self.frames(sound)
    }

    fn frames(&self, sound: Sound) -> Vec<Result<Frame>> {
        let frame = |channels| Frame::new(self.sample_rate, &self.stored, channels);
        sound.into_iter().map(|channels| channels.map(frame)).collect()
    }
}

/// A `.wma` file in memory. The sound of a video file with the ending `.wmv` or `.asf` works too.
#[derive(Clone, Debug)]
pub struct WmaFile<'a> {
    file: AsfFile<'a>,
    sample_rate: u32,
    speakers: Vec<Speaker>,
}

impl<'a> WmaFile<'a> {
    /// Reads the start of a file. If the file has more than one sound, this takes the first one.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let is_wma = |format: &[u8]| {
            let code = Order::Little.field(format, 0, 2);
            matches!(code, Some(0x00a | 0x00b | 0x160..=0x163))
        };
        let file = AsfFile::new(file, is_wma)?;
        let decoder = Decoder::new(file.format)?;
        let (sample_rate, speakers) = (decoder.sample_rate(), decoder.speakers().to_vec());
        Ok(WmaFile { file, sample_rate, speakers })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Decodes the file from the start. After an error it goes on with the next frame.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let mut packets = self.file.packets();
        let mut decoder = Decoder::new(self.file.format).ok();
        let delay = decoder.as_ref().map_or(0, Decoder::delay);
        // Only files with a delay need their length, to find the end.
        let duration = if delay > 0 { self.file.duration } else { 0 };
        let length = u128::from(duration) * u128::from(self.sample_rate);
        let mut ends = Ends {
            delay,
            most_after: delay,
            left: (length > 0).then_some((length / 10_000_000) as usize),
            after: Vec::new(),
        };
        let mut ready = Vec::new().into_iter();
        std::iter::from_fn(move || loop {
            if let Some(frame) = ready.next() {
                return Some(frame);
            }
            let frames = match packets.next() {
                Some(Ok(packet)) => decoder.as_mut()?.decode(&packet),
                Some(Err(error)) => vec![Err(error)],
                None => decoder.take()?.finish(),
            };
            ready = ends.trim(frames).into_iter();
        })
    }
}

/// Leaves out the samples before and after the sound.
struct Ends {
    delay: usize,
    /// How long the sound still is, if the file says it.
    left: Option<usize>,
    /// More samples than this after the end can not only be there to fill up packets.
    most_after: usize,
    /// What comes after the end.
    after: Vec<Result<Frame>>,
}

impl Ends {
    fn trim(&mut self, frames: Vec<Result<Frame>>) -> Vec<Result<Frame>> {
        let mut trimmed = Vec::with_capacity(frames.len());
        for frame in frames {
            let Ok(mut frame) = frame else {
                trimmed.push(frame);
                continue;
            };
            let early = self.delay.min(frame.len());
            self.delay -= early;
            frame.trim(early, usize::MAX);
            let Some(left) = &mut self.left else {
                trimmed.push(Ok(frame));
                continue;
            };
            let mut after = frame.clone();
            let length = frame.len().min(*left);
            *left -= length;
            frame.trim(0, length);
            after.trim(length, usize::MAX);
            trimmed.push(Ok(frame));
            if !after.is_empty() {
                self.after.push(Ok(after));
            }
            // If there is too much after the end, the file has the wrong length.
            if self.after.iter().flatten().map(Frame::len).sum::<usize>() > self.most_after {
                self.left = None;
                trimmed.append(&mut self.after);
            }
        }
        trimmed.retain(|frame| !frame.as_ref().is_ok_and(Frame::is_empty));
        trimmed
    }
}
