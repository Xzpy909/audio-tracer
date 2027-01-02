//! VOC files of Creative for the Sound Blaster. They end with `.voc`.
//!
//! ```no_run
//! let file = std::fs::read("calypso.voc")?;
//! let sound = audio_tracer::voc::VocFile::new(&file)?;
//! for frame in sound.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::adpcm;
use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::{self, AnyDecoder, BlockDecoder, Encoding, Format};

/// A VOC file in memory.
#[derive(Clone, Debug)]
pub struct VocFile<'a> {
    parts: Vec<Part<'a>>,
}

#[derive(Clone, Debug)]
enum Part<'a> {
    Sound(AnyDecoder, &'a [u8]),
    /// It goes on with the sound of the part before.
    More(&'a [u8]),
    /// The samples and how many there are in a second
    Silence(usize, u32),
    Wrong(DecodeError),
}

const CUT_OFF: DecodeError = DecodeError::Invalid("a part of a VOC file is cut off");

impl<'a> VocFile<'a> {
    /// Reads the parts of a file. If the file is cut off, it has the sound up to there.
    ///
    /// Repeated parts are there only once.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let start = Order::Little.field(file, 20, 2);
        let start = start.filter(|_| file.starts_with(b"Creative Voice File\x1a"));
        let start = start.ok_or(DecodeError::Invalid("this is not a VOC file"))?;
        let mut rest = file.get(start as usize..).unwrap_or(&[]);
        let mut parts = Vec::new();
        // The rate and the channels of the next part, if it says them
        let mut extension = None;
        while let &[kind, a, b, c, ref after @ ..] = rest {
            if kind == 0 {
                break;
            }
            let size = u32::from_le_bytes([a, b, c, 0]) as usize;
            let (data, after) = after.split_at(size.min(after.len()));
            rest = after;
            match kind {
                1 | 9 => {
                    let part = sound(kind == 9, data, extension.take());
                    parts.push(
                        part.map_or_else(Part::Wrong, |(decoder, data)| Part::Sound(decoder, data)),
                    );
                }
                2 => parts.push(Part::More(data)),
                3 => {
                    if let &[a, b, rate, ..] = data {
                        let length = usize::from(u16::from_le_bytes([a, b])) + 1;
                        parts.push(Part::Silence(length, old_rate(rate)));
                    }
                }
                8 => extension = data.first_chunk().copied(),
                _ => {}
            }
        }
        Ok(VocFile { parts })
    }

    /// Decodes all sound. The parts of a file can have different sample rates and channels.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let mut parts = self.parts.clone().into_iter();
        let mut decoder = None;
        let mut data: &[u8] = &[];
        let mut silence = (0, 0);
        std::iter::from_fn(move || loop {
            if silence.0 > 0 {
                let length = silence.0.min(4096);
                silence.0 -= length;
                let channels = vec![vec![0.0; length]];
                return Some(Ok(Frame::new(silence.1, &[Speaker::FrontCenter], channels)));
            }
            if let (Some(decoder), false) = (&mut decoder, data.is_empty()) {
                let decoder: &mut dyn BlockDecoder = AnyDecoder::as_blocks_mut(decoder);
                let (packet, rest) = data.split_at(decoder.block().min(data.len()));
                data = rest;
                return Some(decoder.decode(packet));
            }
            match parts.next()? {
                Part::Sound(new, sound) => (decoder, data) = (Some(new), sound),
                Part::More(sound) => data = sound,
                Part::Silence(length, rate) => silence = (length, rate),
                Part::Wrong(error) => {
                    decoder = None;
                    return Some(Err(error));
                }
            }
        })
    }
}

/// The sample rate of older files.
fn old_rate(number: u8) -> u32 {
    1_000_000 / (256 - u32::from(number))
}

/// Reads the settings of a part with sound.
fn sound(is_new: bool, data: &[u8], extension: Option<[u8; 4]>) -> Result<(AnyDecoder, &[u8])> {
    let (rate, channels, code, bits, data) = if is_new {
        let (head, data) = data.split_at_checked(12).ok_or(CUT_OFF)?;
        let rate = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        (rate, head[5], u16::from_le_bytes([head[6], head[7]]), head[4], data)
    } else {
        let (head, data) = data.split_at_checked(2).ok_or(CUT_OFF)?;
        match extension {
            Some([a, b, code, channels]) => {
                let channels = channels.saturating_add(1);
                let time = 65536 - u32::from(u16::from_le_bytes([a, b]));
                (256_000_000 / (u32::from(channels) * time), channels, code.into(), 8, data)
            }
            None => (old_rate(head[0]), 1, head[1].into(), 8, data),
        }
    };
    if rate == 0 || channels == 0 {
        return Err(DecodeError::Invalid("the format of a VOC file is not possible"));
    }
    let speakers = Speaker::usual(channels.into());
    let whole = |encoding, bytes| {
        pcm::Decoder::new(Format::new(encoding, bytes, false), rate, &speakers)
            .map(AnyDecoder::from)
    };
    let packed = |format| adpcm::Decoder::new(format, rate, &speakers).map(AnyDecoder::from);
    let decoder = match code {
        0 if bits == 16 => whole(Encoding::Signed, 2),
        0 => whole(Encoding::Unsigned, 1),
        1 => packed(adpcm::Format::sound_blaster(4)),
        2 => packed(adpcm::Format::sound_blaster(3)),
        3 => packed(adpcm::Format::sound_blaster(2)),
        4 => whole(Encoding::Signed, 2),
        6 => whole(Encoding::ALaw, 1),
        7 => whole(Encoding::MuLaw, 1),
        0x200 => packed(adpcm::Format::Creative),
        _ => Err(DecodeError::Unsupported("this kind of sound in a VOC file")),
    };
    decoder.map(|decoder| (decoder, data))
}
