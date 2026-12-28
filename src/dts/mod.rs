//! DTS, also known as DTS Coherent Acoustics or DTS Digital Surround.
//!
//! [`DtsReader`] finds the packets of `.dts` files, and of DTS that is stored as the samples of a
//! WAV file or an audio CD. For Matroska and MP4 they come from a demuxer. The decoder needs no
//! settings.
//!
//! DTS-HD has a normal DTS frame in each packet and more data after it. This decodes the normal
//! frame, with up to 5.1 channels.
//!
//! ```no_run
//! use audio_tracer::dts::{Decoder, DtsReader};
//!
//! let file = std::fs::read("moonforge.dts")?;
//! let mut decoder = Decoder::new();
//! for packet in DtsReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod codebooks;
mod core;
mod filter;
mod header;
mod tables;

use self::core::{read_bands, Last};
use self::filter::{join_bands, stretch_low, History, LowHistory, BANDS};
use self::header::{extension_size, Header, Packing, EXTENSION_SYNC, SHORTEST};
use crate::bits::BitReader;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// Decodes the packets of a stream, one after the other.
pub struct Decoder {
    dct: Dct4,
    channels: Vec<(Last, History)>,
    low: LowHistory,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

const NO_FRAME: DecodeError = DecodeError::Invalid("a DTS packet has no frame");
const CUT_OFF: DecodeError = DecodeError::Invalid("a DTS frame is cut off");

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder { dct: Dct4::new(BANDS), channels: Vec::new(), low: [0.0; 8] }
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.channels.clear();
        self.low = [0.0; 8];
    }

    /// Decodes a packet. It mostly gives 512 samples for each channel.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let Some(packing) = Packing::find(packet) else {
            return Err(if packet.starts_with(&EXTENSION_SYNC) {
                DecodeError::Unsupported("DTS-HD without a normal DTS frame")
            } else {
                NO_FRAME
            });
        };
        let data = packing.unpack(packet);
        let mut bits = BitReader::new(&data);
        let header = Header::read(&mut bits)?;
        let speakers = header.speakers()?;
        let start = bits.position();
        let mut bits = BitReader::new(data.get(..header.size).ok_or(CUT_OFF)?);
        bits.skip(start)?;

        self.channels.resize(speakers.len(), ([[0.0; 4]; BANDS], History::new()));
        let mut last: Vec<Last> = self.channels.iter().map(|channel| channel.0).collect();
        let (mut bands, low) = read_bands(&header, &mut bits, &mut last)?;
        for (channel, last) in self.channels.iter_mut().zip(last) {
            channel.0 = last;
        }

        let left = speakers.iter().position(|&speaker| speaker == Speaker::FrontLeft);
        let side = speakers.iter().position(|&speaker| speaker == Speaker::SideLeft);
        for left in [left.filter(|_| header.front_sum), side.filter(|_| header.surround_sum)] {
            let Some(left) = left else { continue };
            let (first, second) = bands.split_at_mut(left + 1);
            let (left, right) = (&mut first[left], &mut second[0]);
            for (a, b) in left.iter_mut().flatten().zip(right.iter_mut().flatten()) {
                (*a, *b) = (*a + *b, *a - *b);
            }
        }

        let size = BANDS * header.band_samples;
        let mut output = Vec::with_capacity(speakers.len() + 1);
        for ((_, history), bands) in self.channels.iter_mut().zip(&bands) {
            let mut samples = Vec::with_capacity(size);
            for i in 0..header.band_samples {
                let bands = std::array::from_fn(|band| bands[band][i]);
                join_bands(&mut self.dct, history, header.is_exact, bands, &mut samples);
            }
            output.push(samples);
        }
        let mut speakers = speakers.to_vec();
        if let Some(step) = header.low_frequency {
            let mut samples = Vec::with_capacity(size);
            for sample in low {
                stretch_low(&mut self.low, sample, step, &mut samples);
            }
            samples.resize(size, 0.0);
            speakers.push(Speaker::LowFrequency);
            output.push(samples);
        }
        Ok(Frame::new(header.sample_rate, &speakers, output))
    }
}

/// Gives the packets of a `.dts` file in memory. A packet has a frame and its extensions.
///
/// Damaged parts give an error, and then it goes on with the next packet.
#[derive(Clone, Debug)]
pub struct DtsReader<'a> {
    file: &'a [u8],
}

impl<'a> DtsReader<'a> {
    /// Reads a file from its start.
    pub fn new(file: &'a [u8]) -> Self {
        DtsReader { file }
    }
}

impl<'a> Iterator for DtsReader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // In WAV files there is often silence between the frames.
        while let [0, rest @ ..] = self.file {
            self.file = rest;
        }
        let error = match read_size(self.file) {
            _ if self.file.len() < SHORTEST => return None,
            Ok(size) if size <= self.file.len() => {
                let (packet, rest) = self.file.split_at(size);
                self.file = rest;
                return Some(Ok(packet));
            }
            Ok(_) => CUT_OFF,
            Err(error) => error,
        };
        // Go on with the next place that looks like a frame.
        let is_start = |i: &usize| {
            let rest = &self.file[*i..];
            Packing::find(rest).is_some() || rest.starts_with(&EXTENSION_SYNC)
        };
        let next = (1..self.file.len()).find(is_start).unwrap_or(self.file.len());
        self.file = &self.file[next..];
        Some(Err(error))
    }
}

/// The size of the packet at the start of the data.
fn read_size(data: &[u8]) -> Result<usize> {
    let mut size = 0;
    if let Some(packing) = Packing::find(data) {
        let start = packing.unpack(&data[..data.len().min(2 * SHORTEST)]);
        size = packing.packed_size(Header::read(&mut BitReader::new(&start))?.size);
        // Extensions start at a multiple of 4 bytes.
        let next = size.next_multiple_of(4);
        if data.get(next..).is_some_and(|rest| rest.starts_with(&EXTENSION_SYNC)) {
            size = next;
        }
    }
    while let Some(rest) = data.get(size..).filter(|rest| rest.starts_with(&EXTENSION_SYNC)) {
        size += extension_size(rest)?;
    }
    if size == 0 {
        return Err(NO_FRAME);
    }
    Ok(size)
}
