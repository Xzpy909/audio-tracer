//! GSM 06.10, also known as GSM Full Rate: the sound of the first digital mobile phones.
//!
//! [`GsmFile`] is for `.gsm` files. WAV, W64 and AIFF files with GSM are read by [`wav`](crate::wav) and
//! [`aiff`](crate::aiff), and packets from other containers by [`Decoder`].
//!
//! ```no_run
//! let file = std::fs::read("calypso.gsm")?;
//! let gsm = audio_tracer::gsm::GsmFile::new(&file)?;
//! for frame in gsm.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::bits;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::low_bits;
use crate::pcm::{BlockDecoder, PcmFile};
use std::ops::Deref;

/// A `.gsm` file in memory, which has one channel with 8 kHz. All that it can do is in [`PcmFile`].
#[derive(Clone, Debug)]
pub struct GsmFile<'a>(PcmFile<'a>);

impl<'a> Deref for GsmFile<'a> {
    type Target = PcmFile<'a>;

    fn deref(&self) -> &PcmFile<'a> {
        &self.0
    }
}

impl<'a> GsmFile<'a> {
    /// Checks the first packet.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if file.len() < Packing::Usual.block() || file[0] >> 4 != MAGIC {
            return Err(DecodeError::Invalid("this is not GSM"));
        }
        Ok(GsmFile(PcmFile::with_blocks(Decoder::new(Packing::Usual, 8000), file, None)))
    }
}

/// How packets are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Packing {
    /// 33 bytes for 160 samples.
    Usual,
    /// The one of Microsoft in WAV files: 65 bytes for 320 samples.
    Microsoft,
    /// The one of MSN Messenger, with fewer bits for the pulses: 41 bytes for 320 samples.
    Msn,
}

impl Packing {
    fn block(self) -> usize {
        match self {
            Packing::Usual => 33,
            Packing::Microsoft => 65,
            Packing::Msn => 41,
        }
    }
}

/// The first four bits of a packet with 33 bytes.
const MAGIC: u8 = 13;
/// The samples of a frame, and of each of its four parts.
const FRAME: usize = 160;
const PART: usize = 40;
/// How far back a part can look.
const HISTORY: usize = 120;

/// Decodes packets with one channel.
#[derive(Clone, Debug)]
pub struct Decoder {
    packing: Packing,
    sample_rate: u32,
    /// The sound before the filter: the last [`HISTORY`] samples.
    history: [i16; HISTORY],
    lag: usize,
    /// The logarithms of the factors of the filter in the last frame.
    logs: [i16; 8],
    filter: [i16; 9],
    /// The last sample, for the filter that makes high frequencies quieter again.
    last: i16,
}

impl Decoder {
    /// Makes a decoder. The sample rate is always 8000 on telephones, but files can have another.
    pub fn new(packing: Packing, sample_rate: u32) -> Self {
        Decoder {
            packing,
            sample_rate,
            history: [0; HISTORY],
            lag: 40,
            logs: [0; 8],
            filter: [0; 9],
            last: 0,
        }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// The bytes of a packet: 33, 65 for [`Packing::Microsoft`], or 41 for
    /// [`Packing::Msn`].
    pub fn block(&self) -> usize {
        self.packing.block()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        *self = Decoder::new(self.packing, self.sample_rate);
    }

    /// Decodes a packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        if packet.len() < self.block() {
            return Err(DecodeError::Invalid("a GSM packet is cut off"));
        }
        let mut samples = Vec::with_capacity(2 * FRAME);
        match self.packing {
            Packing::Usual => {
                let mut bits = bits::BitReader::new(packet);
                if bits.bits(4)? != u32::from(MAGIC) {
                    return Err(DecodeError::Invalid("a GSM packet is damaged"));
                }
                self.decode_frame(|count| bits.bits(count), &mut samples)?;
            }
            Packing::Microsoft | Packing::Msn => {
                let mut bits = low_bits::BitReader::new(packet);
                for _ in 0..2 {
                    self.decode_frame(|count| bits.bits(count), &mut samples)?;
                }
            }
        }
        Ok(Frame::from_whole(self.sample_rate, self.speakers(), &[samples], 16))
    }

    fn decode_frame(
        &mut self,
        mut read: impl FnMut(u32) -> Result<u32>,
        samples: &mut Vec<i32>,
    ) -> Result<()> {
        let mut logs = [0; 8];
        for (log, &(bits, offset, inverse)) in logs.iter_mut().zip(&LOGS) {
            let code = read(bits)? as i16 - (1 << (bits - 1));
            let value = multiply(inverse, (code << 10) - 2 * offset);
            *log = value.saturating_add(value);
        }

        let mut sound = [0; HISTORY + FRAME];
        sound[..HISTORY].copy_from_slice(&self.history);
        for (part, start) in (HISTORY..).step_by(PART).take(4).enumerate() {
            let lag = read(7)? as usize;
            if (PART..=HISTORY).contains(&lag) {
                self.lag = lag;
            }
            let gain = GAINS[read(2)? as usize];
            for i in start..start + PART {
                sound[i] = multiply(gain, sound[i - self.lag]);
            }
            let grid = read(2)? as usize;
            let loudest = Loudness::new(read(6)? as i16);
            for i in 0..13 {
                let bits = match (self.packing, part) {
                    (Packing::Msn, 0) if i < 8 => 2,
                    (Packing::Msn, _) => 1,
                    _ => 3,
                };
                // Fewer bits stand for codes that are spread over the same range.
                let code = match (bits, read(bits)?) {
                    (1, code) => 7 * code,
                    (2, code) => [0, 2, 5, 7][code as usize],
                    (_, code) => code,
                };
                let pulse = loudest.scale(code as i16);
                let sample = &mut sound[start + grid + 3 * i];
                *sample = sample.saturating_add(pulse);
            }
        }
        self.history.copy_from_slice(&sound[FRAME..]);

        // The filter changes slowly from the one of the last frame.
        let before = std::mem::replace(&mut self.logs, logs);
        let mix = |f: fn(i16, i16) -> i16| std::array::from_fn(|i| factor(f(before[i], logs[i])));
        let filters = [
            (13, mix(|a, b| (a >> 2) + (b >> 2) + (a >> 1))),
            (14, mix(|a, b| (a >> 1) + (b >> 1))),
            (13, mix(|a, b| (a >> 2) + (b >> 2) + (b >> 1))),
            (120, mix(|_, b| b)),
        ];
        let mut sound = sound[HISTORY..].iter();
        for (length, factors) in filters {
            samples
                .extend(sound.by_ref().take(length).map(|&sample| self.filter(&factors, sample)));
        }
        Ok(())
    }

    #[inline]
    fn filter(&mut self, factors: &[i16; 8], mut sample: i16) -> i32 {
        for i in (0..8).rev() {
            sample = sample.saturating_sub(multiply(factors[i], self.filter[i]));
            self.filter[i + 1] = self.filter[i].saturating_add(multiply(factors[i], sample));
        }
        self.filter[0] = sample;
        self.last = sample.saturating_add(multiply(self.last, 28180));
        i32::from(self.last.saturating_add(self.last) & !7)
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn stored_speakers(&self) -> &[Speaker] {
        Decoder::speakers(self)
    }

    fn block(&self) -> usize {
        self.packing.block()
    }

    fn samples_in(&self, size: usize) -> usize {
        match self.packing {
            Packing::Usual => size / 33 * FRAME,
            Packing::Microsoft | Packing::Msn => size / self.packing.block() * 2 * FRAME,
        }
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}

/// The product of two numbers below 1, which are stored with 15 bits after the point.
#[inline]
fn multiply(a: i16, b: i16) -> i16 {
    ((i32::from(a) * i32::from(b) + 0x4000) >> 15).min(0x7fff) as i16
}

/// For each factor of the filter: its bits, what is added, and by what it is multiplied.
const LOGS: [(u32, i16, i16); 8] = [
    (6, 0, 13107),
    (6, 0, 13107),
    (5, 2048, 13107),
    (5, -2560, 13107),
    (4, 94, 19223),
    (4, -1792, 17476),
    (3, -341, 31454),
    (3, -1144, 29708),
];

/// How loud the sound from before is repeated.
const GAINS: [i16; 4] = [3277, 11469, 21299, 32767];

/// Turns a logarithm into the factor.
fn factor(log: i16) -> i16 {
    let size = log.saturating_abs();
    let factor = match size {
        0..11059 => size << 1,
        11059..20070 => size + 11059,
        _ => (size >> 2).saturating_add(26112),
    };
    if log < 0 {
        -factor
    } else {
        factor
    }
}

/// The loudest pulse of a part.
struct Loudness {
    factor: i16,
    shift: i32,
}

impl Loudness {
    fn new(code: i16) -> Self {
        let mut exponent = if code > 15 { (code >> 3) - 1 } else { 0 };
        let mut mantissa = code - (exponent << 3);
        if mantissa == 0 {
            (exponent, mantissa) = (-4, 15);
        }
        while mantissa <= 7 {
            mantissa = mantissa << 1 | 1;
            exponent -= 1;
        }
        // These are 9/16 to 16/16.
        let factor = [18431, 20479, 22527, 24575, 26623, 28671, 30719, 32767];
        Loudness { factor: factor[mantissa as usize - 8], shift: 6 - i32::from(exponent) }
    }

    fn scale(&self, code: i16) -> i16 {
        let half = if self.shift > 0 { 1 << (self.shift - 1) } else { 0 };
        multiply(self.factor, (2 * code - 7) << 12).saturating_add(half) >> self.shift
    }
}
