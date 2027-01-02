//! AOB files of DVD-Audio discs, with samples without compression or MLP.
//!
//! ```no_run
//! let file = std::fs::read("ats_01_1.aob")?;
//! let sound = audio_tracer::aob::AobFile::new(&file)?;
//! for frame in sound.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::error::{DecodeError, Result};
use crate::frame::Frame;
use crate::{lpcm, truehd};

/// An AOB file in memory.
#[derive(Clone, Debug)]
pub struct AobFile<'a> {
    parts: Vec<Part<'a>>,
}

/// Packets of the same kind that follow each other.
#[derive(Clone, Debug)]
enum Part<'a> {
    Lpcm(Vec<&'a [u8]>),
    /// Without the heads, as packets of MLP go on in the next ones of the file.
    Mlp(Vec<u8>),
}

impl<'a> AobFile<'a> {
    /// Looks for the sound in a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if !file.starts_with(&[0, 0, 1, 0xba]) {
            return Err(DecodeError::Invalid("this is not an AOB file"));
        }
        let mut parts = Vec::new();
        for packet in packets(file) {
            let sound = || {
                let size = u16::from_be_bytes([*packet.get(2)?, *packet.get(3)?]);
                packet.get(4 + usize::from(size)..)
            };
            match (packet[0], parts.last_mut()) {
                (0xa0, Some(Part::Lpcm(packets))) => packets.push(packet),
                (0xa0, _) => parts.push(Part::Lpcm(vec![packet])),
                (0xa1, Some(Part::Mlp(data))) => data.extend(sound().unwrap_or(&[])),
                (0xa1, _) => parts.push(Part::Mlp(sound().unwrap_or(&[]).to_vec())),
                _ => {}
            }
        }
        if parts.is_empty() {
            return Err(DecodeError::Invalid("there is no sound in an AOB file"));
        }
        Ok(AobFile { parts })
    }

    /// Decodes all sound. The tracks of a disc can have different sample rates and channels.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        self.parts.iter().flat_map(|part| -> Box<dyn Iterator<Item = Result<Frame>> + '_> {
            match part {
                Part::Lpcm(packets) => {
                    let mut decoder = lpcm::DvdAudioDecoder::new();
                    Box::new(packets.iter().map(move |packet| decoder.decode(packet)))
                }
                Part::Mlp(data) => {
                    let mut decoder = truehd::Decoder::new();
                    let reader = truehd::TrueHdReader::new(data);
                    Box::new(reader.map(move |packet| decoder.decode(packet?)))
                }
            }
        })
    }
}

/// The content of the packets that can have sound, each with at least one byte.
fn packets(mut rest: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || loop {
        let start = rest.windows(3).position(|three| three == [0, 0, 1])?;
        rest = &rest[start..];
        let kind = *rest.get(3)?;
        if kind == 0xba {
            // This has a fixed size, apart from the bytes that fill it up
            let size = 14 + usize::from(rest.get(13)? & 7);
            rest = rest.get(size..)?;
            continue;
        }
        if kind < 0xbb {
            rest = &rest[3..];
            continue;
        }
        let size = usize::from(u16::from_be_bytes([*rest.get(4)?, *rest.get(5)?]));
        let (content, after) = rest[6..].split_at(size.min(rest.len() - 6));
        rest = after;
        if kind == 0xbd {
            let head = content.get(2).map_or(0, |&size| 3 + usize::from(size));
            if let Some(packet) = content.get(head..).filter(|packet| !packet.is_empty()) {
                return Some(packet);
            }
        }
    })
}
