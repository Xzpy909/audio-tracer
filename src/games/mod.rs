//! The sound of games, in the files that they have for it or in their videos.
//!
//! ```no_run
//! let file = std::fs::read("calypso.roq")?;
//! let sound = audio_tracer::games::GameFile::new(&file)?;
//! for frame in sound.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Some games have a module of their own: [`adx`](crate::adx), [`bink`](crate::bink),
//! [`brstm`](crate::brstm), [`hca`](crate::hca), [`smacker`](crate::smacker) and [`vag`](crate::vag).

mod cd_xa;
mod interplay;
mod maxis;
mod roq;
mod sierra;
mod thp;
mod westwood;

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// The kinds of files that [`GameFile`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// CD-ROM XA: files copied from a CD with all of its sectors, mostly of the PlayStation. They end with
    /// `.str` or `.xa`.
    CdXa,
    /// Videos of Interplay, which end with `.mve`.
    Interplay,
    /// Sound of Maxis games, which ends with `.xa`.
    Maxis,
    /// Videos of Quake III and other games, which end with `.roq`.
    Roq,
    /// Sound of Sierra games, which ends with `.sol`.
    Sierra,
    /// Videos of the GameCube and the Wii, which end with `.thp`.
    Thp,
    /// Sound of Westwood games, which ends with `.aud`.
    Westwood,
}

/// A file of a game in memory.
#[derive(Clone, Debug)]
pub struct GameFile<'a> {
    kind: Kind,
    tracks: usize,
    sound: Sound<'a>,
}

/// What the modules find in a file.
#[derive(Clone, Debug)]
struct Sound<'a> {
    sample_rate: u32,
    channels: usize,
    packets: Vec<&'a [u8]>,
    decoder: Decoder,
}

/// The decoders. They give samples with 16 bits for each channel.
#[derive(Clone, Debug)]
enum Decoder {
    CdXa(cd_xa::Decoder),
    Interplay(interplay::Decoder),
    Maxis(maxis::Decoder),
    Roq(roq::Decoder),
    Sierra(sierra::Decoder),
    Thp(thp::Decoder),
    Westwood(westwood::Decoder),
}

const CUT_OFF: DecodeError = DecodeError::Invalid("the start of a game file is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("a packet with the sound of a game is damaged");
const NO_SOUND: DecodeError = DecodeError::Invalid("there is no such sound in a game file");
const NO_FORMAT: DecodeError =
    DecodeError::Invalid("the format of the sound in a game file is not possible");

impl<'a> GameFile<'a> {
    /// Reads the start of a file, and finds its first track. If the file is cut off, it has the sound up
    /// to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        Self::with_track(file, 0)
    }

    /// The same for one of the tracks, which count from 0 on.
    pub fn with_track(file: &'a [u8], track: usize) -> Result<Self> {
        let kind = Kind::find(file)
            .ok_or(DecodeError::Invalid("this is not a file of a game that is supported"))?;
        let one = |sound: Result<Sound<'a>>| Ok((1, sound?));
        let (tracks, sound) = match kind {
            Kind::CdXa => cd_xa::read(file, track),
            Kind::Interplay => interplay::read(file, track),
            Kind::Maxis => one(maxis::read(file)),
            Kind::Roq => one(roq::read(file)),
            Kind::Sierra => one(sierra::read(file)),
            Kind::Thp => one(thp::read(file)),
            Kind::Westwood => one(westwood::read(file)),
        }?;
        if track >= tracks {
            return Err(NO_SOUND);
        }
        if sound.sample_rate == 0 || sound.channels == 0 {
            return Err(NO_FORMAT);
        }
        Ok(GameFile { kind, tracks, sound })
    }

    /// Which kind of file it is.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// How many tracks there are. They can be languages, or other sounds of a game.
    pub fn tracks(&self) -> usize {
        self.tracks
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sound.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> Vec<Speaker> {
        Speaker::usual(self.sound.channels)
    }

    /// Decodes all sound of the track.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let Sound { sample_rate, channels, packets, mut decoder } = self.sound.clone();
        let speakers = Speaker::usual(channels);
        packets.into_iter().map(move |packet| {
            let samples = match &mut decoder {
                Decoder::CdXa(decoder) => decoder.decode(packet),
                Decoder::Interplay(decoder) => decoder.decode(packet),
                Decoder::Maxis(decoder) => decoder.decode(packet),
                Decoder::Roq(decoder) => decoder.decode(packet),
                Decoder::Sierra(decoder) => decoder.decode(packet),
                Decoder::Thp(decoder) => decoder.decode(packet),
                Decoder::Westwood(decoder) => decoder.decode(packet),
            }?;
            Ok(Frame::from_whole(sample_rate, &speakers, &samples, 16))
        })
    }
}

impl Kind {
    /// Finds out the kind from the start of a file.
    pub fn find(file: &[u8]) -> Option<Self> {
        Some(match file {
            [b'R', b'I', b'F', b'F', _, _, _, _, b'C', b'D', b'X', b'A', ..] => Kind::CdXa,
            _ if file.starts_with(&cd_xa::SYNC) => Kind::CdXa,
            _ if file.starts_with(b"Interplay MVE File\x1a\0") => Kind::Interplay,
            [b'X', b'A', 0 | b'I' | b'J', 0, ..] => Kind::Maxis,
            [0x84, 0x10, 0xff, 0xff, 0xff, 0xff, ..] => Kind::Roq,
            [0x0d | 0x8d, 11 | 12, b'S', b'O', b'L', 0, ..] => Kind::Sierra,
            [b'T', b'H', b'P', 0, ..] => Kind::Thp,
            _ if file.get(16..20) == Some(&[0xaf, 0xde, 0, 0]) => Kind::Westwood,
            _ => return None,
        })
    }
}

/// Limits a sample to 16 bits.
fn limit(sample: i32) -> i32 {
    sample.clamp(-0x8000, 0x7fff)
}

/// Reads a number with the lowest byte first.
fn number(data: &[u8], start: usize, size: usize) -> Result<usize> {
    let number = crate::chunks::Order::Little.field(data, start, size);
    number.map(|number| number as usize).ok_or(CUT_OFF)
}

/// Gives each channel its samples, where the channels take turns.
fn split(samples: impl IntoIterator<Item = i32>, channels: usize) -> Vec<Vec<i32>> {
    let mut output = vec![Vec::new(); channels];
    for (i, sample) in samples.into_iter().enumerate() {
        output[i % channels].push(sample);
    }
    let length = output[channels - 1].len();
    output.iter_mut().for_each(|channel| channel.truncate(length));
    output
}
