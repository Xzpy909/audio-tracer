//! 8SVX and 16SV files of the Amiga. They mostly end with `.8svx` or `.iff`.
//!
//! ```no_run
//! let file = std::fs::read("calypso.8svx")?;
//! let sound = audio_tracer::svx::SvxFile::new(&file)?;
//! for frame in sound.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// An 8SVX or 16SV file in memory.
#[derive(Clone, Debug)]
pub struct SvxFile<'a> {
    sample_rate: u32,
    speakers: Vec<Speaker>,
    kind: Kind,
    /// The sound of one channel after the other.
    channels: Vec<&'a [u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bytes,
    Words,
    Fibonacci,
    Exponential,
}

/// The samples in a frame, which is even for both samples in a byte.
const FRAME: usize = 4096;

impl<'a> SvxFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    ///
    /// An instrument can have the same sound in more than one octave. They follow each other.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        const LAYOUT: Layout = Layout { order: Order::Big, name: 4, size: 4, counted: 0, align: 2 };
        let is_wide = match (file.get(..4), file.get(8..12)) {
            (Some(b"FORM"), Some(b"8SVX")) => false,
            (Some(b"FORM"), Some(b"16SV")) => true,
            _ => return Err(DecodeError::Invalid("this is not an 8SVX file")),
        };
        let mut settings = None;
        let mut speakers = vec![Speaker::FrontCenter];
        for part in LAYOUT.chunks(&file[12..]) {
            match part.name {
                b"VHDR" => {
                    let rate = Order::Big.field(part.data, 12, 2);
                    settings = rate.zip(part.data.get(15).copied());
                }
                b"CHAN" if part.data.get(..4) == Some(&[0, 0, 0, 6]) => {
                    speakers = Speaker::usual(2)
                }
                b"BODY" => {
                    let (sample_rate, compression) =
                        settings.filter(|settings| settings.0 > 0).ok_or(DecodeError::Invalid(
                            "the format of an 8SVX file is not possible",
                        ))?;
                    let kind = match compression {
                        0 if is_wide => Kind::Words,
                        0 => Kind::Bytes,
                        1 if !is_wide => Kind::Fibonacci,
                        2 if !is_wide => Kind::Exponential,
                        _ => {
                            return Err(DecodeError::Unsupported(
                                "this kind of sound in an 8SVX file",
                            ))
                        }
                    };
                    let size = (part.size as usize).max(part.data.len()) / speakers.len();
                    let size = if is_wide { size / 2 * 2 } else { size };
                    let mut channels: Vec<_> = part.data.chunks(size.max(1)).collect();
                    channels.resize(speakers.len(), &[]);
                    return Ok(SvxFile {
                        sample_rate: sample_rate as u32,
                        speakers,
                        kind,
                        channels,
                    });
                }
                _ => {}
            }
        }
        Err(DecodeError::Invalid("an 8SVX file has no sound"))
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The number of samples in each channel.
    pub fn len(&self) -> u64 {
        let size = self.channels.iter().map(|data| data.len()).max().unwrap_or(0);
        match self.kind {
            Kind::Bytes => size as u64,
            Kind::Words => size as u64 / 2,
            _ => 2 * size.saturating_sub(2) as u64,
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Decodes all samples.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let file = self.clone();
        // Before compressed samples, there is an unused byte and the sample before the first one.
        let start = |data: &&[u8]| data.get(1).map_or(0, |&byte| i32::from(byte as i8));
        let mut last: Vec<_> = file.channels.iter().map(start).collect();
        let (mut at, length) = (0, file.len() as usize);
        std::iter::from_fn(move || {
            let count = FRAME.min(length - at);
            if count == 0 {
                return None;
            }
            let channels = file.channels.iter().zip(&mut last).map(|(data, last)| {
                let mut next = |i: usize| -> Option<i32> {
                    Some(match file.kind {
                        Kind::Bytes => i32::from(*data.get(i)? as i8) * 256,
                        Kind::Words => {
                            let bytes = data.get(2 * i..2 * i + 2)?;
                            i32::from(i16::from_be_bytes([bytes[0], bytes[1]]))
                        }
                        kind => {
                            let code = data.get(2 + i / 2)? >> if i % 2 == 1 { 0 } else { 4 } & 15;
                            *last = (*last + step(kind, code.into())).clamp(-128, 127);
                            *last * 256
                        }
                    })
                };
                // A cut off file has silence at the end of the second channel
                let samples = (at..at + count).map(|i| next(i).unwrap_or(0) as f32 / 32768.0);
                samples.collect()
            });
            let frame = Frame::new(file.sample_rate, &file.speakers, channels.collect());
            at += count;
            Some(Ok(frame))
        })
    }
}

/// How much a code goes up or down.
fn step(kind: Kind, code: usize) -> i32 {
    const FIBONACCI: [i32; 16] = [-34, -21, -13, -8, -5, -3, -2, -1, 0, 1, 2, 3, 5, 8, 13, 21];
    const EXPONENTIAL: [i32; 16] = [-128, -64, -32, -16, -8, -4, -2, -1, 0, 1, 2, 4, 8, 16, 32, 64];
    if kind == Kind::Fibonacci {
        FIBONACCI[code]
    } else {
        EXPONENTIAL[code]
    }
}
