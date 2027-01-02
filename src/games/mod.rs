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

mod acm;
mod argonaut;
mod bmv;
mod cd_xa;
mod cunning;
mod ea;
mod gremlin;
mod ima;
mod interplay;
mod maxis;
mod nintendo;
mod paf;
mod plain;
mod roq;
mod sierra;
mod smush;
mod thp;
mod vmd;
mod westwood;
mod xan;

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// The kinds of files that [`GameFile`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// Sound of Interplay, which ends with `.acm`.
    Acm,
    /// Sound of High Voltage Software, which ends with `.tun` or `.pcm`.
    Alp,
    /// Sound with `vs12` in its head, which ends with `.apm`.
    Apm,
    /// Sound of Argonaut games, which ends with `.asf`.
    Argonaut,
    /// AST files of the GameCube and the Wii.
    Ast,
    /// Videos of Discworld II, which end with `.bmv`.
    Bmv,
    /// CD-ROM XA: files copied from a CD with all of its sectors, mostly of the PlayStation. They end with
    /// `.str` or `.xa`.
    CdXa,
    /// Sound of Cryo games, which ends with `.apc`.
    Cryo,
    /// Banks with sounds of Cunning Developments. Each track is a sound.
    Cunning,
    /// DTK: sound that the GameCube plays from its discs. It ends with `.adp`.
    Dtk,
    /// Files and videos of Electronic Arts, with many endings such as `.asf`, `.dct`, `.mad`, `.tgq`, `.tgv`,
    /// `.vp6` and `.wve`.
    Ea,
    /// Sound of newer games of Electronic Arts, which ends with `.cdata`.
    EaCdata,
    /// 4X Movie, which ends with `.4xm` or `.4xa`.
    FourX,
    /// Sound of Funcom games, which ends with `.iss`.
    Funcom,
    /// Videos of Gremlin, which end with `.gdv`.
    Gremlin,
    /// Videos of Interplay, which end with `.mve`.
    Interplay,
    /// Sound of games of Simon & Schuster Interactive, which ends with `.vag`, but is not the one of the
    /// PlayStation.
    Kvag,
    /// Sound of Maxis games, which ends with `.xa`.
    Maxis,
    /// Videos of Amazing Studio, which end with `.paf`.
    Paf,
    /// Sound of Radical Entertainment, which ends with `.rsd`.
    Radical,
    /// Videos of Entertainment Software Partners, which end with `.rl2`.
    Rl2,
    /// RoQ videos, which end with `.roq`.
    Roq,
    /// Sound of Sierra games, which ends with `.sol`.
    Sierra,
    /// Videos and sound of Beam Software, which end with `.vb` and `.son`.
    Siff,
    /// SMJPEG videos, which end with `.mjpg`.
    Smjpeg,
    /// Videos of LucasArts, which end with `.san` and `.znm`. Older ones have other sound, which is not
    /// supported.
    Smush,
    /// Videos of the GameCube and the Wii, which end with `.thp`.
    Thp,
    /// Videos of Sierra and Coktel Vision, which end with `.vmd`.
    Vmd,
    /// Videos of Westwood games, which end with `.vqa`.
    Vqa,
    /// Sound of Westwood games, which ends with `.aud`.
    Westwood,
    /// Videos of Wing Commander III, which end with `.mve`.
    WingCommander,
    /// AVI videos with the sound of the games after that one.
    Xan,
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
    /// How many samples each channel has, if the file says it.
    length: u64,
}

impl<'a> Sound<'a> {
    fn new(sample_rate: u32, channels: usize, packets: Vec<&'a [u8]>, decoder: Decoder) -> Self {
        Sound { sample_rate, channels, packets, decoder, length: u64::MAX }
    }
}

/// The decoders. They give samples with 16 bits for each channel.
#[derive(Clone, Debug)]
enum Decoder {
    Acm(acm::Decoder),
    Argonaut(argonaut::Decoder),
    Bmv(bmv::Decoder),
    CdXa(cd_xa::Decoder),
    Cunning(cunning::Decoder),
    Ea(ea::Decoder),
    Gremlin(gremlin::Decoder),
    Ima(ima::Decoder),
    Interplay(interplay::Decoder),
    Maxis(maxis::Decoder),
    Nintendo(nintendo::Decoder),
    Paf(paf::Decoder),
    Plain(plain::Decoder),
    Roq(roq::Decoder),
    Sierra(sierra::Decoder),
    Smush(smush::Decoder),
    Thp(thp::Decoder),
    Vmd(vmd::Decoder),
    Westwood(westwood::Decoder),
    Xan(xan::Decoder),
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
            Kind::Acm => one(acm::read(file)),
            Kind::Alp => one(ima::read_alp(file)),
            Kind::Apm => one(ima::read_apm(file)),
            Kind::Argonaut => one(argonaut::read(file)),
            Kind::Ast => one(nintendo::read_ast(file)),
            Kind::Bmv => one(bmv::read(file)),
            Kind::CdXa => cd_xa::read(file, track),
            Kind::Cryo => one(ima::read_apc(file)),
            Kind::Cunning => cunning::read(file, track),
            Kind::Dtk => one(nintendo::read_dtk(file)),
            Kind::Ea => one(ea::read(file)),
            Kind::EaCdata => one(ea::read_cdata(file)),
            Kind::FourX => ima::read_4xm(file, track),
            Kind::Funcom => one(ima::read_iss(file)),
            Kind::Gremlin => one(gremlin::read(file)),
            Kind::Interplay => interplay::read(file, track),
            Kind::Kvag => one(ima::read_kvag(file)),
            Kind::Maxis => one(maxis::read(file)),
            Kind::Paf => one(paf::read(file)),
            Kind::Radical => one(ima::read_radical(file)),
            Kind::Rl2 => one(plain::read_rl2(file)),
            Kind::Roq => one(roq::read(file)),
            Kind::Sierra => one(sierra::read(file)),
            Kind::Siff => one(plain::read_siff(file)),
            Kind::Smjpeg => one(ima::read_smjpeg(file)),
            Kind::Smush => one(smush::read(file)),
            Kind::Thp => one(thp::read(file)),
            Kind::Vmd => one(vmd::read(file)),
            Kind::Vqa => one(westwood::read_vqa(file)),
            Kind::Westwood => one(westwood::read_aud(file)),
            Kind::WingCommander => one(plain::read_wing_commander(file)),
            Kind::Xan => one(xan::read(file)),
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
        let Sound { sample_rate, channels, packets, mut decoder, length } = self.sound.clone();
        let speakers = Speaker::usual(channels);
        let mut left = length;
        packets.into_iter().map_while(move |packet| {
            if left == 0 {
                return None;
            }
            let samples = match &mut decoder {
                Decoder::Acm(decoder) => decoder.decode(packet),
                Decoder::Argonaut(decoder) => decoder.decode(packet),
                Decoder::Bmv(decoder) => decoder.decode(packet),
                Decoder::CdXa(decoder) => decoder.decode(packet),
                Decoder::Cunning(decoder) => decoder.decode(packet),
                Decoder::Ea(decoder) => decoder.decode(packet),
                Decoder::Gremlin(decoder) => decoder.decode(packet),
                Decoder::Ima(decoder) => decoder.decode(packet),
                Decoder::Interplay(decoder) => decoder.decode(packet),
                Decoder::Maxis(decoder) => decoder.decode(packet),
                Decoder::Nintendo(decoder) => decoder.decode(packet),
                Decoder::Paf(decoder) => decoder.decode(packet),
                Decoder::Plain(decoder) => decoder.decode(packet),
                Decoder::Roq(decoder) => decoder.decode(packet),
                Decoder::Sierra(decoder) => decoder.decode(packet),
                Decoder::Smush(decoder) => decoder.decode(packet),
                Decoder::Thp(decoder) => decoder.decode(packet),
                Decoder::Vmd(decoder) => decoder.decode(packet),
                Decoder::Westwood(decoder) => decoder.decode(packet),
                Decoder::Xan(decoder) => decoder.decode(packet),
            };
            Some(samples.map(|samples| {
                let mut frame = Frame::from_whole(sample_rate, &speakers, &samples, 16);
                frame.trim(0, left.min(frame.len() as u64) as usize);
                left -= frame.len() as u64;
                frame
            }))
        })
    }
}

impl Kind {
    /// Finds out the kind from the start of a file.
    pub fn find(file: &[u8]) -> Option<Self> {
        Some(match file {
            [b'R', b'I', b'F', b'F', _, _, _, _, b'C', b'D', b'X', b'A', ..] => Kind::CdXa,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'4', b'X', b'M', b'V', ..] => Kind::FourX,
            [b'F', b'O', b'R', b'M', _, _, _, _, b'M', b'O', b'V', b'E', ..] => Kind::WingCommander,
            [b'F', b'O', b'R', b'M', _, _, _, _, b'R', b'L', b'V', b'2' | b'3', ..] => Kind::Rl2,
            [b'S', b'I', b'F', b'F', _, _, _, _, b'V', b'B', b'V', b'1', ..] => Kind::Siff,
            [b'S', b'I', b'F', b'F', _, _, _, _, b'S', b'O', b'U', b'N', ..] => Kind::Siff,
            [0x94, 0x19, 0x11, 0x29, ..] => Kind::Gremlin,
            [b'F', b'O', b'R', b'M', _, _, _, _, b'W', b'V', b'Q', b'A', ..] => Kind::Vqa,
            [0x97, 0x28, 3, 1, ..] => Kind::Acm,
            [b'S', b'A', b'N', b'M', _, _, _, _, b'S', b'H', b'D', b'R', ..] => Kind::Smush,
            [b'A', b'L', b'P', b' ', ..] => Kind::Alp,
            [0, 0x20, ..] if file.get(20..24) == Some(b"vs12") => Kind::Apm,
            [b'A', b'S', b'F', 0, ..] => Kind::Argonaut,
            [b'S', b'T', b'R', b'M', ..] if file.get(64..68) == Some(b"BLCK") => Kind::Ast,
            [b'K', b'V', b'A', b'G', ..] => Kind::Kvag,
            [b'R', b'S', b'D', b'2'..=b'6', ..] => Kind::Radical,
            _ if ea::is_ea(file) => Kind::Ea,
            _ if file.starts_with(b"CRYO_APC") => Kind::Cryo,
            _ if file.starts_with(b"IMA_ADPCM_Sound") => Kind::Funcom,
            _ if file.starts_with(b"\0\nSMJPEG") => Kind::Smjpeg,
            _ if file.starts_with(b"Packed Animation File V1.0\n(c) 1992-96 Amazing Studio") => {
                Kind::Paf
            }
            _ if file.starts_with(&cd_xa::SYNC) => Kind::CdXa,
            _ if file.starts_with(b"Interplay MVE File\x1a\0") => Kind::Interplay,
            [b'X', b'A', 0 | b'I' | b'J', 0, ..] => Kind::Maxis,
            [0x84, 0x10, 0xff, 0xff, 0xff, 0xff, ..] => Kind::Roq,
            [0x0d | 0x8d, 11 | 12, b'S', b'O', b'L', 0, ..] => Kind::Sierra,
            [b'T', b'H', b'P', 0, ..] => Kind::Thp,
            _ if file.get(16..20) == Some(&[0xaf, 0xde, 0, 0]) => Kind::Westwood,
            _ if ea::is_cdata(file) => Kind::EaCdata,
            _ if xan::is_xan(file) => Kind::Xan,
            _ if vmd::is_vmd(file) => Kind::Vmd,
            _ if cunning::is_bank(file) => Kind::Cunning,
            _ if nintendo::is_dtk(file) => Kind::Dtk,
            _ if bmv::is_bmv(file) => Kind::Bmv,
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
