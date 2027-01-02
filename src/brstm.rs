//! BRSTM files with music of Wii games. They end with `.brstm`.
//!
//! ```no_run
//! let file = std::fs::read("calypso.brstm")?;
//! let sound = audio_tracer::brstm::BrstmFile::new(&file)?;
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
use crate::pcm::{self, AnyDecoder, Encoding, Format};

/// A BRSTM file in memory.
#[derive(Clone, Debug)]
pub struct BrstmFile<'a> {
    decoder: AnyDecoder,
    sample_rate: u32,
    speakers: Vec<Speaker>,
    length: u64,
    /// Where the sound starts again after the end
    repeat: Option<u64>,
    /// The bytes of each channel in a packet
    block: usize,
    /// The same in the last packet, with and without those that fill it up
    last: (usize, usize),
    /// The bytes of each channel that belong together
    unit: usize,
    data: &'a [u8],
}

const CUT_OFF: DecodeError = DecodeError::Invalid("the start of a BRSTM file is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("the format of a BRSTM file is not possible");

impl<'a> BrstmFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if !file.starts_with(b"RSTM\xfe\xff") {
            return Err(DecodeError::Invalid("this is not a BRSTM file"));
        }
        let number = |data: &[u8], start| {
            Order::Big.field(data, start, 4).map(|x| x as usize).ok_or(CUT_OFF)
        };
        let head = file.get(number(file, 16)?..).ok_or(CUT_OFF)?;
        if !head.starts_with(b"HEAD") {
            return Err(DAMAGED);
        }
        // The places count from here
        let head = &head[8..];
        let settings = head.get(number(head, 4)?..).ok_or(CUT_OFF)?;
        let &[codec, has_loop, count, _, a, b, ..] = settings else { return Err(CUT_OFF) };
        let sample_rate = u32::from(u16::from_be_bytes([a, b]));
        let count = usize::from(count);
        let length = number(settings, 12)?;
        let start = number(settings, 16)?;
        let block = number(settings, 24)?;
        let last = (number(settings, 40)?, number(settings, 32)?);
        if sample_rate == 0 || count == 0 || block == 0 || block % 8 != 0 || last.1 > last.0 {
            return Err(DAMAGED);
        }
        let speakers = Speaker::usual(count);
        let plain = |bytes| {
            let format = Format::new(Encoding::Signed, bytes, true);
            pcm::Decoder::new(format, sample_rate, &speakers).map(AnyDecoder::from)
        };
        let (decoder, unit) = match codec {
            0 => (plain(1)?, 1),
            1 => (plain(2)?, 2),
            2 => {
                let list = head.get(number(head, 20)?..).ok_or(CUT_OFF)?;
                let factors = |i: usize| {
                    let channel = head.get(number(list, 8 + 8 * i)?..).ok_or(CUT_OFF)?;
                    let data = head.get(number(channel, 4)?..).and_then(|data| data.get(..32));
                    let data = data.ok_or(CUT_OFF)?;
                    let factor = |k: usize| i16::from_be_bytes([data[2 * k], data[2 * k + 1]]);
                    Ok(std::array::from_fn(|k| [factor(2 * k), factor(2 * k + 1)]))
                };
                let factors = (0..count).map(factors).collect::<Result<_>>()?;
                let format = adpcm::Format::gamecube(factors);
                (adpcm::Decoder::new(format, sample_rate, &speakers)?.into(), 8)
            }
            _ => return Err(DecodeError::Unsupported("this kind of sound in a BRSTM file")),
        };
        let repeat = (has_loop != 0).then_some(number(settings, 8)? as u64);
        let data = file.get(start..).ok_or(CUT_OFF)?;
        let length = length as u64;
        Ok(BrstmFile { decoder, sample_rate, speakers, length, repeat, block, last, unit, data })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The number of samples in each channel, as the file says it.
    pub fn len(&self) -> u64 {
        self.length
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// The sample where the music goes on after its end, if it repeats.
    pub fn loop_start(&self) -> Option<u64> {
        self.repeat
    }

    /// Decodes all samples once.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let mut file = self.clone();
        let count = file.speakers.len();
        std::iter::from_fn(move || {
            if file.length == 0 || file.data.len() < count * file.unit {
                return None;
            }
            // Only the last packet can have another size
            let whole = file.decoder.samples_in(file.block.saturating_mul(count)) as u64;
            let (stored, used) =
                if file.length > whole { (file.block, file.block) } else { file.last };
            let size = stored.saturating_mul(count).min(file.data.len());
            let (packet, rest) = file.data.split_at(size);
            let used = used.min(packet.len());
            file.data = rest;
            // The decoders want the channels to take turns after few bytes
            let mut units = Vec::with_capacity(used * count);
            for start in (0..used).step_by(file.unit) {
                for channel in 0..count {
                    let at = channel * stored + start;
                    let part = packet.get(at..at + file.unit.min(used - start));
                    units.extend_from_slice(part.unwrap_or(&[]));
                }
            }
            let result = file.decoder.as_blocks_mut().decode(&units).map(|mut frame| {
                frame.trim(0, file.length.min(frame.len() as u64) as usize);
                frame
            });
            file.length = file.length.saturating_sub(whole);
            if rest.is_empty() {
                file.length = 0;
            }
            Some(result)
        })
    }
}
