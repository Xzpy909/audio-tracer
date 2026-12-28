//! MP3, also known as MPEG audio layer III, from 8 to 48 kHz.
//!
//! [`Mp3File`] plays a whole file without the silence that encoders add, and can start at any place.
//! For Matroska, MP4 and other files, a demuxer gives the packets for [`Decoder`]. It needs no
//! settings.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.mp3")?;
//! let mp3 = audio_tracer::mp3::Mp3File::new(&file)?;
//! // Without the first 30 seconds. All of it is in `mp3.frames()`.
//! for frame in mp3.frames_from(30 * u64::from(mp3.sample_rate())) {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod bands;
mod file;
mod header;
mod huffman;
mod huffman_tables;
mod hybrid;
mod requantize;
mod scale_factors;
mod side_info;
mod stereo;
mod stream;

pub use file::Mp3File;

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::mp2::filter::{Filter, History};
use bands::LINES;
use header::Header;
use hybrid::{Subbands, SLOTS, SUBBANDS};
use scale_factors::ScaleFactors;
use side_info::{Granule, SideInfo};

/// How far the main data of a frame can reach back into the frames before it, in bytes.
const MAX_MAIN_DATA_BEGIN: usize = 511;

const NO_FRAME: DecodeError = DecodeError::Invalid("an MP3 frame does not start as it should");
const CUT_OFF: DecodeError = DecodeError::Invalid("an MP3 frame is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("an MP3 frame is damaged");

/// What one channel keeps from one granule to the next.
#[derive(Clone, Debug)]
struct Channel {
    overlap: Subbands,
    history: History,
}

impl Channel {
    fn new() -> Self {
        Channel { overlap: [[0.0; SLOTS]; SUBBANDS], history: History::new() }
    }
}

/// The lines of one channel, ready for the transforms.
struct Spectrum {
    lines: [f32; LINES],
    scales: ScaleFactors,
}

/// Decodes the packets of a stream, one after the other.
///
/// A packet can need data from several packets before it. At the start of a stream and after a
/// [`reset`](Self::reset), what is missing is silent.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// The end of the main data of the frames before, then the one of this frame.
    main_data: Vec<u8>,
    filter: Filter,
    /// One or two, as in the last frame.
    channels: Vec<Channel>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder { main_data: Vec::new(), filter: Filter::new(), channels: Vec::new() }
    }

    /// Forgets the packets before. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.main_data.clear();
        self.channels.clear();
    }

    /// Decodes a packet. It gives 1152 samples for each channel, or 576 with 24 kHz or less.
    ///
    /// After an error, the next packets can be decoded.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let header = Header::parse(packet).ok_or(NO_FRAME);
        let frame = header.and_then(|header| match header.frame_length() {
            Some(length) => Ok((header, packet.get(..length).ok_or(CUT_OFF)?)),
            None => Ok((header, packet)),
        });
        match frame {
            Ok((header, frame)) => {
                let (frame, result) = self.decode_frame(&header, frame);
                result.map(|()| frame)
            }
            Err(error) => {
                self.forget_main_data();
                Err(error)
            }
        }
    }

    /// Takes the main data of a frame without decoding it, for the frames that come after.
    fn feed(&mut self, header: &Header, frame: &[u8]) {
        let surplus = self.main_data.len().saturating_sub(MAX_MAIN_DATA_BEGIN);
        self.main_data.drain(..surplus);
        let main_data = frame.get(header.main_data_offset()..).unwrap_or(&[]);
        self.main_data.extend_from_slice(main_data);
    }

    /// Forgets the main data of the frames before, because something is missing after them.
    fn forget_main_data(&mut self) {
        self.main_data.clear();
    }

    /// Decodes a frame. What can't be decoded is silent, and gives an error next to the sound.
    fn decode_frame(&mut self, header: &Header, frame: &[u8]) -> (Frame, Result<()>) {
        self.feed(header, frame);
        // A second channel goes on with the sound of the only one before.
        let last = self.channels.last().cloned().unwrap_or_else(Channel::new);
        self.channels.resize(header.channels, last);

        let mut result = Ok(());
        let side_info = frame.get(header.side_info_offset()..).unwrap_or(&[]);
        let side_info = SideInfo::parse(side_info, header).unwrap_or_default();
        let new_length = frame.len().saturating_sub(header.main_data_offset());
        // The start is missing if this is the first frame, or if one before is damaged.
        let start = (self.main_data.len() - new_length).checked_sub(side_info.main_data_begin);

        let mut position = start.unwrap_or(0) * 8;
        let mut first_scales = [None, None];
        let mut output = vec![Vec::with_capacity(header.samples_per_frame()); header.channels];
        for granule in &side_info.granules[..header.granules()] {
            let mut spectra = [None, None];
            for channel in 0..header.channels {
                let Some(info) = &granule[channel] else {
                    // Without its length, nothing after it can be found.
                    position = self.main_data.len() * 8;
                    result = Err(DAMAGED);
                    continue;
                };
                let end = position + info.bit_length;
                if start.is_some() && end <= self.main_data.len() * 8 {
                    let first: Option<&ScaleFactors> = first_scales[channel].as_ref();
                    let shared = first.map(|first| (first, side_info.shared_scales[channel]));
                    let mut bits = BitReader::new(&self.main_data);
                    bits.skip(position).expect("the end is in the data");
                    let scales = ScaleFactors::read(&mut bits, header, info, channel, shared);
                    first_scales[channel] = Some(scales.clone());
                    let (spectrum, is_whole) = read_spectrum(&mut bits, end, info, scales);
                    spectra[channel] = Some(spectrum);
                    result = result.and(is_whole);
                } else if start.is_some() {
                    result = Err(DAMAGED);
                }
                position = end;
            }

            if let ([Some(left), Some(right)], Some(info)) = (&mut spectra, &granule[1]) {
                let lines = [&mut left.lines, &mut right.lines];
                stereo::apply(header, &info.bands, &right.scales, lines);
            }

            for (i, (state, output)) in self.channels.iter_mut().zip(&mut output).enumerate() {
                let mut subbands = [[0.0; SLOTS]; SUBBANDS];
                match (&mut spectra[i], &granule[i]) {
                    (Some(spectrum), Some(info)) => {
                        let lines = &mut spectrum.lines;
                        hybrid::transform(info, lines, &mut state.overlap, &mut subbands);
                    }
                    _ => hybrid::finish(&mut state.overlap, &mut subbands),
                }
                for time in 0..SLOTS {
                    let bands = subbands.map(|samples| samples[time]);
                    self.filter.join(&mut state.history, &bands, output);
                }
            }
        }
        let speakers = Speaker::usual(header.channels);
        (Frame::new(header.sample_rate(), &speakers, output), result)
    }
}

/// Reads what comes after the scale factors.
fn read_spectrum(
    bits: &mut BitReader,
    end: usize,
    info: &Granule,
    scales: ScaleFactors,
) -> (Spectrum, Result<()>) {
    let mut values = [0; LINES];
    let mut lines = [0.0; LINES];
    let (count, result) = if bits.position() <= end {
        huffman::read_lines(bits, end, info, &mut values)
    } else {
        // Without sound, some encoders leave out the scale factors too.
        (0, if info.paired_lines > 0 { Err(DAMAGED) } else { Ok(()) })
    };
    requantize::requantize(&values, count, info, &scales, &mut lines);
    (Spectrum { lines, scales }, result)
}
