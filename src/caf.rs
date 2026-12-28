//! CAF files, the Core Audio Format of Apple.
//!
//! Such a file can hold many formats. [`CafFile::frames`] decodes samples without compression, µ-law,
//! A-law, ADPCM and ALAC. For the others, [`CafFile::packets`] gives what is stored.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.caf")?;
//! let caf = audio_tracer::caf::CafFile::new(&file)?;
//! for frame in caf.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::adpcm;
use crate::alac;
use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::labels;
use crate::pcm::{self, Encoding, Format};

/// A CAF file in memory.
#[derive(Clone, Debug)]
pub struct CafFile<'a> {
    description: Description,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
    settings: &'a [u8],
    table: Option<Table<'a>>,
    data: &'a [u8],
}

const NO_FORMAT: DecodeError = DecodeError::Invalid("a CAF file does not say what it holds");
const NOT_POSSIBLE: DecodeError = DecodeError::Invalid("the format of a CAF file is not possible");
const LAYOUT: Layout = Layout { order: Order::Big, name: 4, size: 8, counted: 0, align: 1 };

/// Uncompressed samples come in packets of this many.
const PCM_PACKET: usize = 4096;

/// What the file says about its sound.
#[derive(Clone, Copy, Debug)]
struct Description {
    sample_rate: u32,
    codec: [u8; 4],
    flags: u32,
    /// The size of a packet, or 0 if each has its own.
    bytes: usize,
    /// The samples in a packet for each channel, or 0 if each has its own.
    samples: usize,
    channels: usize,
}

/// The list of packets.
#[derive(Clone, Copy, Debug)]
struct Table<'a> {
    /// The samples in each channel, without what is only there for the encoder.
    length: u64,
    /// The samples to leave out at the start.
    start: u64,
    sizes: &'a [u8],
}

impl<'a> CafFile<'a> {
    /// Reads a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if file.get(..4) != Some(b"caff") {
            return Err(DecodeError::Invalid("this is not a CAF file"));
        }
        let mut description = None;
        let mut speakers = None;
        let mut settings: &[u8] = &[];
        let (mut table, mut data) = (None, None);
        for chunk in LAYOUT.chunks(file.get(8..).unwrap_or(&[])) {
            match chunk.name {
                b"desc" => description = Some(Description::read(chunk.data)?),
                b"chan" => speakers = labels::read(chunk.data),
                b"kuki" => settings = chunk.data,
                b"pakt" => table = Table::read(chunk.data),
                // This starts with a number that only programs for editing need. A size of -1 stands
                // for everything up to the end.
                b"data" => data = Some(chunk.data.get(4..).unwrap_or(&[])),
                _ => {}
            }
        }
        let description = description.ok_or(NO_FORMAT)?;
        let stored = speakers
            .filter(|speakers| speakers.len() == description.channels)
            .unwrap_or_else(|| Speaker::usual(description.channels));
        Ok(CafFile {
            description,
            speakers: Speaker::sorted(&stored),
            stored,
            settings,
            table,
            data: data.ok_or(DecodeError::Invalid("a CAF file has no sound"))?,
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.description.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The speakers in the order in which the packets have their channels.
    pub fn stored_speakers(&self) -> &[Speaker] {
        &self.stored
    }

    /// Four letters for the format of the sound, such as `lpcm`, `alac` or `aac `.
    pub fn codec(&self) -> &[u8; 4] {
        &self.description.codec
    }

    /// What the decoder of the format needs to know. Not all formats have this.
    pub fn settings(&self) -> &'a [u8] {
        self.settings
    }

    /// The packets as they are stored. Uncompressed samples are split into parts.
    ///
    /// If the file is cut off, the first missing packet gives an error, and it is the last one.
    pub fn packets(&self) -> impl Iterator<Item = Result<&'a [u8]>> + use<'a> {
        let Description { bytes, samples, .. } = self.description;
        let fixed = if samples == 1 { bytes.saturating_mul(PCM_PACKET) } else { bytes };
        let mut sizes = self.table.map_or(&[][..], |table| table.sizes);
        let mut rest = self.data;
        let mut is_cut_off = false;
        std::iter::from_fn(move || {
            if is_cut_off || (fixed > 0 && rest.is_empty()) {
                return None;
            }
            let size = if fixed > 0 {
                fixed.min(rest.len())
            } else {
                let size = read_size(&mut sizes)?;
                if samples == 0 {
                    // The number of samples
                    read_size(&mut sizes)?;
                }
                size
            };
            let packet;
            (packet, rest) = match rest.split_at_checked(size) {
                Some((packet, rest)) => (Ok(packet), rest),
                None => {
                    is_cut_off = true;
                    (Err(DecodeError::Invalid("a packet of a CAF file is cut off")), rest)
                }
            };
            Some(packet)
        })
    }

    /// Decodes all packets. After a damaged one, it goes on with the next.
    ///
    /// If the format is one of those that it can not decode, there is only an error.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let (decoder, error) = match self.decoder() {
            Ok(decoder) => (Some(decoder), None),
            Err(error) => (None, Some(Err(error))),
        };
        let frames = decoder.map(|decoder| self.frames_with(decoder));
        error.into_iter().chain(frames.into_iter().flatten())
    }

    fn frames_with(&self, mut decoder: Decoder) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let start = self.table.map_or(0, |table| table.start);
        let end = self.table.map_or(u64::MAX, |table| start.saturating_add(table.length));
        let mut position = 0;
        self.packets().map(move |packet| {
            let mut frame = match &mut decoder {
                Decoder::Pcm(decoder) => decoder.decode(packet?)?,
                Decoder::Alac(decoder) => decoder.decode(packet?)?,
                Decoder::Adpcm(decoder) => decoder.decode(packet?)?,
            };
            let place = |sample: u64| usize::try_from(sample.saturating_sub(position)).ok();
            let (first, last) = (place(start), place(end));
            position += frame.len() as u64;
            frame.trim(first.unwrap_or(usize::MAX), last.unwrap_or(usize::MAX));
            Ok(frame)
        })
    }

    fn decoder(&self) -> Result<Decoder> {
        let Description { sample_rate, bytes, samples, channels, .. } = self.description;
        let is_float = self.description.flags & 1 > 0;
        let (encoding, big_endian) = match &self.description.codec {
            b"lpcm" if is_float => (Encoding::Float, self.description.flags & 2 == 0),
            b"lpcm" => (Encoding::Signed, self.description.flags & 2 == 0),
            b"ulaw" => (Encoding::MuLaw, true),
            b"alaw" => (Encoding::ALaw, true),
            b"alac" => return alac::Decoder::new(self.settings).map(Decoder::Alac),
            b"ima4" => return self.adpcm_decoder(adpcm::Format::Apple),
            // These have the numbers of WAV files.
            b"ms\0\x02" => {
                let format = adpcm::Format::microsoft(bytes, Vec::new());
                return self.adpcm_decoder(format);
            }
            b"ms\0\x11" => return self.adpcm_decoder(adpcm::Format::ima(bytes, 4)),
            _ => return Err(DecodeError::Unsupported("this kind of sound in a CAF file")),
        };
        if samples != 1 || bytes == 0 || !bytes.is_multiple_of(channels) {
            return Err(NOT_POSSIBLE);
        }
        let format = Format { encoding, bytes: bytes / channels, big_endian };
        pcm::Decoder::new(format, sample_rate, &self.stored).map(Decoder::Pcm)
    }

    fn adpcm_decoder(&self, format: adpcm::Format) -> Result<Decoder> {
        let decoder = adpcm::Decoder::new(format, self.description.sample_rate, &self.stored)?;
        if decoder.block() != self.description.bytes {
            return Err(NOT_POSSIBLE);
        }
        Ok(Decoder::Adpcm(decoder))
    }
}

enum Decoder {
    Pcm(pcm::Decoder),
    Alac(alac::Decoder),
    Adpcm(adpcm::Decoder),
}

impl Description {
    fn read(content: &[u8]) -> Result<Self> {
        let field = |start, size| Order::Big.field(content, start, size).ok_or(NO_FORMAT);
        let sample_rate = f64::from_bits(field(0, 8)?).round();
        let codec = field(8, 4)? as u32;
        let channels = field(24, 4)? as usize;
        if !(1.0..=f64::from(u32::MAX)).contains(&sample_rate) || !(1..=0xffff).contains(&channels)
        {
            return Err(NOT_POSSIBLE);
        }
        Ok(Description {
            sample_rate: sample_rate as u32,
            codec: codec.to_be_bytes(),
            flags: field(12, 4)? as u32,
            bytes: field(16, 4)? as usize,
            samples: field(20, 4)? as usize,
            channels,
        })
    }
}

impl<'a> Table<'a> {
    fn read(content: &'a [u8]) -> Option<Self> {
        let field = |start, size| Order::Big.field(content, start, size);
        let sizes = content.get(24..)?;
        Some(Table { length: field(8, 8)?, start: field(16, 4)?, sizes })
    }
}

/// Reads a number with 7 bits in each byte. The highest bit says that more follow.
fn read_size(sizes: &mut &[u8]) -> Option<usize> {
    let mut size = 0usize;
    loop {
        let (&byte, rest) = sizes.split_first()?;
        *sizes = rest;
        size = size << 7 | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some(size);
        }
    }
}
