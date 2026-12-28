//! DSD, the sound of the Super Audio CD, in DSF (`.dsf`) and DSDIFF (`.dff`) files.
//!
//! DSD has only one bit for each sample, but millions of them in a second. [`DsdFile::frames`] turns
//! it into normal samples, one for 8 bits. For the most common kind, that gives a sample rate of
//! 352.8 kHz. [`DsdFile::packets`] gives the bits, for devices that can play them.
//!
//! DFF files can be compressed without a loss, which is called DST. They work the same way.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.dsf")?;
//! let dsd = audio_tracer::dsd::DsdFile::new(&file)?;
//! for frame in dsd.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod dst;
pub(crate) mod filter;

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use filter::DsdFilter;

/// A DSF or DFF file in memory.
#[derive(Clone, Debug)]
pub struct DsdFile<'a> {
    bit_rate: u32,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
    /// The bytes of each channel, if the file says it.
    length: Option<u64>,
    storage: Storage,
    data: &'a [u8],
}

/// How the bits are stored.
#[derive(Clone, Copy, Debug)]
enum Storage {
    /// Each channel has this many bytes, one after the other.
    Blocks { size: usize, is_low_first: bool },
    /// Each channel has one byte.
    Bytes,
    /// Packets with DST.
    Compressed,
}

const NO_FORMAT: DecodeError = DecodeError::Invalid("a DSD file does not say what it holds");
const NO_SOUND: DecodeError = DecodeError::Invalid("a DSD file has no sound");
const DSF: Layout = Layout { order: Order::Little, name: 4, size: 8, counted: 12, align: 1 };
const DFF: Layout = Layout { order: Order::Big, name: 4, size: 8, counted: 0, align: 2 };

/// Bits that are not compressed come in packets of this many bytes for each channel.
const PACKET: usize = 4096;
/// The packets with DST in a second.
const DST_RATE: u32 = 75;

impl<'a> DsdFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        match (file.get(..4), file.get(12..16)) {
            (Some(b"DSD "), _) => Self::read_dsf(file),
            (Some(b"FRM8"), Some(b"DSD ")) => Self::read_dff(&file[16..]),
            _ => Err(DecodeError::Invalid("this is not a DSD file")),
        }
    }

    fn read_dsf(file: &'a [u8]) -> Result<Self> {
        use Speaker::*;
        let mut dsd = None;
        for chunk in DSF.chunks(file) {
            match chunk.name {
                b"fmt " => {
                    let field = |start: usize, size| {
                        Order::Little.field(chunk.data, start, size).ok_or(NO_FORMAT)
                    };
                    if field(4, 4)? != 0 {
                        return Err(DecodeError::Unsupported("this kind of sound in a DSF file"));
                    }
                    let channels = field(12, 4)? as usize;
                    let speakers = match (field(8, 4)?, channels) {
                        (5, 4) => vec![FrontLeft, FrontRight, FrontCenter, LowFrequency],
                        _ => Speaker::usual(channels.min(256)),
                    };
                    let size = field(32, 4)? as usize;
                    if !(1..256).contains(&channels) || !(1..=1 << 20).contains(&size) {
                        return Err(DecodeError::Invalid(
                            "the format of a DSF file is not possible",
                        ));
                    }
                    let is_low_first = match field(20, 4)? {
                        1 => true,
                        8 => false,
                        _ => return Err(DecodeError::Unsupported("DSF with this many bits")),
                    };
                    dsd = Some(DsdFile {
                        bit_rate: field(16, 4)? as u32,
                        stored: speakers,
                        speakers: Vec::new(),
                        length: Some(field(24, 8)?.div_ceil(8)),
                        storage: Storage::Blocks { size, is_low_first },
                        data: &[],
                    });
                }
                b"data" => {
                    let mut dsd = dsd.ok_or(NO_FORMAT)?;
                    dsd.data = chunk.data;
                    return dsd.check();
                }
                _ => {}
            }
        }
        Err(NO_SOUND)
    }

    fn read_dff(rest: &'a [u8]) -> Result<Self> {
        let (mut bit_rate, mut speakers) = (0, Vec::new());
        for chunk in DFF.chunks(rest) {
            let storage = match chunk.name {
                b"PROP" if chunk.data.starts_with(b"SND ") => {
                    for chunk in DFF.chunks(&chunk.data[4..]) {
                        match chunk.name {
                            b"FS  " => {
                                let rate = Order::Big.field(chunk.data, 0, 4);
                                bit_rate = rate.ok_or(NO_FORMAT)? as u32;
                            }
                            b"CHNL" => {
                                let names = chunk.data.get(2..).unwrap_or(&[]).chunks_exact(4);
                                speakers = names.map(dff_speaker).collect();
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                b"DSD " => Storage::Bytes,
                b"DST " => Storage::Compressed,
                _ => continue,
            };
            let (stored, speakers, length, data) = (speakers, Vec::new(), None, chunk.data);
            return DsdFile { bit_rate, stored, speakers, length, storage, data }.check();
        }
        Err(NO_SOUND)
    }

    fn check(mut self) -> Result<Self> {
        self.speakers = Speaker::sorted(&self.stored);
        if self.stored.is_empty() || self.bit_rate < 8 {
            return Err(NO_FORMAT);
        }
        if matches!(self.storage, Storage::Compressed) {
            if self.speakers.len() > dst::MOST_CHANNELS {
                return Err(DecodeError::Invalid("DST has too many channels"));
            }
            if !self.bit_rate.is_multiple_of(8 * DST_RATE) || self.bit_rate > 1 << 26 {
                return Err(DecodeError::Unsupported("DST with this sample rate"));
            }
        }
        Ok(self)
    }

    /// How many bits a channel has in a second. The most common number is 2822400.
    pub fn bit_rate(&self) -> u32 {
        self.bit_rate
    }

    /// The sample rate of the frames.
    pub fn sample_rate(&self) -> u32 {
        self.bit_rate / 8
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The speakers in the order in which the [`packets`](Self::packets) have their channels.
    pub fn stored_speakers(&self) -> &[Speaker] {
        &self.stored
    }

    /// The bits, without turning them into samples. Each packet has a list of bytes for each channel,
    /// in the order of [`stored_speakers`](Self::stored_speakers). The first bit is the highest one
    /// of a byte.
    ///
    /// After a damaged packet, it goes on with the next.
    pub fn packets(&self) -> impl Iterator<Item = Result<Vec<Vec<u8>>>> + use<'a> {
        let (storage, data, channels) = (self.storage, self.data, self.speakers.len());
        let dst_size = (self.bit_rate / DST_RATE / 8) as usize;
        let mut rest = data;
        let mut chunks = DFF.chunks(data);
        let mut left = self.length.map_or(usize::MAX, |l| usize::try_from(l).unwrap_or(usize::MAX));
        std::iter::from_fn(move || match storage {
            Storage::Compressed => {
                let chunk = chunks.find(|chunk| chunk.name == b"DSTF")?;
                if (chunk.data.len() as u64) < chunk.size {
                    return Some(Err(DecodeError::Invalid("a DST packet is cut off")));
                }
                Some(dst::decode(chunk.data, channels, dst_size))
            }
            Storage::Bytes => {
                let size = PACKET.min(rest.len() / channels);
                let packet;
                (packet, rest) = rest.split_at(size * channels);
                let channel = |i| packet.iter().skip(i).step_by(channels).copied().collect();
                (size > 0).then(|| Ok((0..channels).map(channel).collect()))
            }
            Storage::Blocks { size, is_low_first } => {
                let (packet, after) = rest.split_at_checked(size * channels)?;
                rest = after;
                // The last blocks are filled up.
                let used = size.min(left);
                left -= used;
                let channel = |block: &[u8]| -> Vec<u8> {
                    if is_low_first {
                        block[..used].iter().map(|byte| byte.reverse_bits()).collect()
                    } else {
                        block[..used].to_vec()
                    }
                };
                (used > 0).then(|| Ok(packet.chunks_exact(size).map(channel).collect()))
            }
        })
    }

    /// Turns all packets into normal samples.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let mut filters = vec![DsdFilter::new(); self.speakers.len()];
        let (sample_rate, speakers) = (self.sample_rate(), self.stored.clone());
        self.packets().map(move |packet| {
            let packet = packet?;
            let channels = packet.iter().zip(&mut filters);
            let channels = channels.map(|(bytes, f)| bytes.iter().map(|&b| f.add(b)).collect());
            Ok(Frame::new(sample_rate, &speakers, channels.collect()))
        })
    }
}

fn dff_speaker(name: &[u8]) -> Speaker {
    match name {
        // The first two are for files with only two channels.
        b"SLFT" | b"MLFT" => Speaker::FrontLeft,
        b"SRGT" | b"MRGT" => Speaker::FrontRight,
        b"C   " => Speaker::FrontCenter,
        b"LFE " => Speaker::LowFrequency,
        b"LS  " => Speaker::BackLeft,
        b"RS  " => Speaker::BackRight,
        _ => Speaker::Unknown,
    }
}
