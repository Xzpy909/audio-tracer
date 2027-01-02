//! Windows Media Audio, usually in files with the ending `.wma`. This decodes WMA Standard
//! (versions 1 and 2), WMA Professional, WMA Lossless, and XMA, which is the one of the Xbox 360.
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
mod xma;

use crate::asf::AsfFile;
use crate::chunks::{Layout, Order};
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

/// Decodes the packets of WMA and XMA.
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
    Xma(xma::Decoder),
}

/// The channels of each frame that a packet completes.
type Sound = Vec<Result<Vec<Vec<f32>>>>;

impl Decoder {
    /// Makes a decoder from the settings of a stream. They are what Windows calls a
    /// `WAVEFORMATEX`. Files have them in this form, also the ones with the endings `.mkv` and
    /// `.avi`.
    pub fn new(format: &[u8]) -> Result<Self> {
        if let Some(0x165 | 0x166) = Order::Little.field(format, 0, 2) {
            return Decoder::new_xma(&xma::Settings::read(format)?);
        }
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

    fn new_xma(settings: &xma::Settings) -> Result<Self> {
        let channels = settings.channels();
        let stored = Speaker::named(settings.mask, channels);
        Ok(Decoder {
            kind: Kind::Xma(xma::Decoder::new(settings)?),
            block: xma::PACKET,
            sample_rate: settings.sample_rate,
            speakers: Speaker::sorted(&stored),
            stored,
        })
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
            Kind::Pro(_) | Kind::Lossless(_) | Kind::Xma(_) => 0,
        }
    }

    /// Forgets the packets before. Call this after a jump to another place. WMA Lossless then gives
    /// errors up to the next place where decoding can start.
    pub fn reset(&mut self) {
        match &mut self.kind {
            Kind::Standard(decoder) => decoder.reset(),
            Kind::Pro(decoder) => decoder.reset(),
            Kind::Lossless(decoder) => decoder.reset(),
            Kind::Xma(decoder) => decoder.reset(),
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
                Kind::Xma(decoder) => decoder.decode(block, &mut sound),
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
            Kind::Xma(decoder) => decoder.finish(&mut sound),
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
        let length = u128::from(self.file.duration) * u128::from(self.sample_rate);
        let mut ends = Ends::new(delay, Some((length / 10_000_000) as usize));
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

/// Adds the settings that `.xwma` files leave out, because they are always the same there.
fn with_own(format: &[u8]) -> Vec<u8> {
    let mut format = format.to_vec();
    if Order::Little.field(&format, 16, 2).unwrap_or(0) > 0 || format.len() < 16 {
        return format;
    }
    format.truncate(16);
    let (code, depth) = (format[0], format[14]);
    match (code, format[1]) {
        (0x61, 1) => format.extend([10, 0, 0, 0, 0, 0, 31, 0, 0, 0, 0, 0]),
        (0x62, 1) => {
            format.extend([18, 0, depth]);
            format.extend([0; 13]);
            format.extend([0xe0, 0, 0, 0]);
        }
        _ => {}
    }
    format
}

/// A `.xma` or `.xwma` file in memory. Both are sounds of games in the form of a WAV file: XMA for
/// the Xbox 360, and other kinds of WMA.
#[derive(Clone, Debug)]
pub struct XmaFile<'a> {
    decoder: Decoder,
    data: &'a [u8],
    /// The samples of the whole sound, if the file says it.
    length: Option<usize>,
}

impl<'a> XmaFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let (Some(b"RIFF"), Some(b"WAVE" | b"XWMA")) = (file.get(..4), file.get(8..12)) else {
            return Err(DecodeError::Invalid("not an XMA file"));
        };
        let layout = Layout { order: Order::Little, name: 4, size: 4, counted: 0, align: 2 };
        let (mut decoder, mut data, mut bytes) = (None, None, None);
        for chunk in layout.chunks(&file[12..]) {
            match chunk.name {
                // Some files have the other form of the settings under this name.
                b"fmt " if matches!(chunk.data, [3 | 4, 1..=32, ..]) => {
                    decoder = Some(Decoder::new_xma(&xma::Settings::read_own(chunk.data)?)?);
                }
                b"fmt " => decoder = Some(Decoder::new(&with_own(chunk.data))?),
                b"XMA2" => {
                    decoder = Some(Decoder::new_xma(&xma::Settings::read_own(chunk.data)?)?);
                }
                // Up to each packet, the size of the sound with 16 bits
                b"dpds" => {
                    let last = chunk.data.len().saturating_sub(4);
                    bytes = Order::Little.field(chunk.data, last / 4 * 4, 4);
                }
                b"data" => data = data.or(Some(chunk.data)),
                _ => {}
            }
        }
        match (decoder, data) {
            (Some(decoder), Some(data)) => {
                let length = bytes.map(|bytes| bytes as usize / 2 / decoder.speakers.len());
                Ok(XmaFile { decoder, data, length })
            }
            (None, _) => Err(DecodeError::Invalid("an XMA file does not say what it holds")),
            (_, None) => Err(DecodeError::Invalid("an XMA file has no sound")),
        }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// Decodes the file from the start. After an error it goes on with the next frame.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let mut decoder = Some(self.decoder.clone());
        let mut packets = self.data.chunks(self.decoder.block);
        let mut ends = Ends::new(self.decoder.delay(), self.length);
        let mut ready = Vec::new().into_iter();
        std::iter::from_fn(move || loop {
            if let Some(frame) = ready.next() {
                return Some(frame);
            }
            let frames = match packets.next() {
                Some(packet) => decoder.as_mut()?.decode(packet),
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
    fn new(delay: usize, length: Option<usize>) -> Self {
        // Only sounds with a delay need their length, to find the end.
        let left = length.filter(|&length| delay > 0 && length > 0);
        Ends { delay, left, most_after: delay, after: Vec::new() }
    }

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
