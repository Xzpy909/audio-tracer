//! SBC, the format that all Bluetooth headphones have, and its kind for calls (mSBC).
//!
//! ```no_run
//! use audio_tracer::sbc::{Decoder, SbcReader};
//!
//! let file = std::fs::read("calypso.sbc")?;
//! let mut decoder = Decoder::new();
//! for packet in SbcReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use std::f32::consts::PI;

const NOT_SBC: DecodeError = DecodeError::Invalid("this is not SBC");
const DAMAGED: DecodeError = DecodeError::Invalid("an SBC packet is damaged");
const CUT_OFF: DecodeError = DecodeError::Invalid("an SBC packet is cut off");

/// How the two channels are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Mono,
    /// Each channel has its own share of the bits.
    Dual,
    Stereo,
    /// Some bands are stored as the sum and the difference.
    Joint,
}

/// What the start of a packet says.
#[derive(Clone, Copy, Debug)]
struct Header {
    /// The number of the sample rate.
    rate: usize,
    mode: Mode,
    bands: usize,
    blocks: usize,
    /// Whether the bits go by the loudness that is heard, and not by the one that is stored.
    by_hearing: bool,
    /// How many bits there are for a block.
    pool: usize,
}

const HEADER_SIZE: usize = 4;

impl Header {
    fn read(packet: &[u8]) -> Result<Self> {
        let &[sync, settings, pool, _] = packet.first_chunk().ok_or(NOT_SBC)?;
        match sync {
            0x9c => {}
            // Calls always have the same settings.
            0xad if settings == 0 && pool == 0 => {
                return Ok(Header {
                    rate: 0,
                    mode: Mode::Mono,
                    bands: 8,
                    blocks: 15,
                    by_hearing: true,
                    pool: 26,
                })
            }
            _ => return Err(NOT_SBC),
        }
        let modes = [Mode::Mono, Mode::Dual, Mode::Stereo, Mode::Joint];
        let header = Header {
            rate: usize::from(settings >> 6),
            mode: modes[usize::from(settings >> 2 & 3)],
            bands: if settings & 1 == 1 { 8 } else { 4 },
            blocks: 4 + 4 * usize::from(settings >> 4 & 3),
            by_hearing: settings & 2 == 0,
            pool: pool.into(),
        };
        let shared = if matches!(header.mode, Mode::Mono | Mode::Dual) { 1 } else { 2 };
        if header.pool > 16 * header.bands * shared {
            return Err(DAMAGED);
        }
        Ok(header)
    }

    fn channels(&self) -> usize {
        if self.mode == Mode::Mono {
            1
        } else {
            2
        }
    }

    fn sample_rate(&self) -> u32 {
        [16000, 32000, 44100, 48000][self.rate]
    }

    /// The bits for the joined bands and for the loudness of all bands.
    fn side_bits(&self) -> usize {
        let joint = if self.mode == Mode::Joint { self.bands } else { 0 };
        joint + 4 * self.bands * self.channels()
    }

    /// The bytes of the packet.
    fn size(&self) -> usize {
        let shares = if self.mode == Mode::Dual { 2 } else { 1 };
        HEADER_SIZE + (self.side_bits() + self.blocks * self.pool * shares).div_ceil(8)
    }

    /// The checksum of everything but the samples.
    fn check(&self, packet: &[u8]) -> u8 {
        let bit = |i: usize| packet[i / 8] >> (7 - i % 8) & 1;
        let side = 8 * HEADER_SIZE;
        (8..24)
            .chain(side..side + self.side_bits())
            .map(bit)
            .fold(0x0f, |crc, bit| crc << 1 ^ if crc >> 7 ^ bit == 1 { 0x1d } else { 0 })
    }

    /// How many bits each sample has. The channels share them, if there is more than one here.
    fn share_bits(&self, scales: &[[u8; 8]]) -> [[u32; 8]; 2] {
        let mut needs = [[0i32; 8]; 2];
        for (needs, scales) in needs.iter_mut().zip(scales) {
            for (band, (need, &scale)) in needs.iter_mut().zip(&scales[..self.bands]).enumerate() {
                *need = match i32::from(scale) {
                    scale if !self.by_hearing => scale,
                    0 => -5,
                    scale => match scale - self.offset(band) {
                        need @ 1.. => need / 2,
                        need => need,
                    },
                };
            }
        }
        let places = || (0..self.bands).flat_map(|band| (0..scales.len()).map(move |c| (c, band)));

        // Lowers the floor until no more bits are left.
        let pool = self.pool as i32;
        let mut floor = places().map(|(c, band)| needs[c][band]).max().unwrap_or(0) + 1;
        let (mut count, mut more) = (0, 0);
        loop {
            floor -= 1;
            count += more;
            more = places()
                .map(|(c, band)| match needs[c][band] - floor {
                    1 => 2,
                    2..16 => 1,
                    _ => 0,
                })
                .sum();
            if count + more >= pool {
                break;
            }
        }
        if count + more == pool {
            count += more;
            floor -= 1;
        }

        let mut bits = [[0; 8]; 2];
        for (c, band) in places() {
            bits[c][band] = match needs[c][band] - floor {
                ..2 => 0,
                size => size.min(16) as u32,
            };
        }
        // What is left goes to the lowest bands.
        for (c, band) in places() {
            if count >= pool {
                break;
            }
            if (2..16).contains(&bits[c][band]) {
                bits[c][band] += 1;
                count += 1;
            } else if needs[c][band] == floor + 1 && pool > count + 1 {
                bits[c][band] = 2;
                count += 2;
            }
        }
        for (c, band) in places() {
            if count >= pool {
                break;
            }
            if bits[c][band] < 16 {
                bits[c][band] += 1;
                count += 1;
            }
        }
        bits
    }

    /// How much quieter a band is heard.
    fn offset(&self, band: usize) -> i32 {
        const FOUR: [[i32; 4]; 4] = [[-1, 0, 0, 0], [-2, 0, 0, 1], [-2, 0, 0, 1], [-2, 0, 0, 1]];
        const EIGHT: [[i32; 8]; 4] = [
            [-2, 0, 0, 0, 0, 0, 0, 1],
            [-3, 0, 0, 0, 0, 0, 1, 2],
            [-4, 0, 0, 0, 0, 0, 1, 2],
            [-4, 0, 0, 0, 0, 0, 1, 2],
        ];
        if self.bands == 4 {
            FOUR[self.rate][band]
        } else {
            EIGHT[self.rate][band]
        }
    }
}

/// Finds the packets of a file or a stream in memory.
#[derive(Clone, Debug)]
pub struct SbcReader<'a> {
    file: &'a [u8],
}

impl<'a> SbcReader<'a> {
    /// Starts at the first packet.
    pub fn new(file: &'a [u8]) -> Self {
        SbcReader { file }
    }
}

impl<'a> Iterator for SbcReader<'a> {
    type Item = Result<&'a [u8]>;

    /// Gives one packet. What is not one gives an error, and the next packet comes after it.
    fn next(&mut self) -> Option<Self::Item> {
        let size = |file: &[u8]| Header::read(file).map(|header| header.size());
        let error = match size(self.file) {
            _ if self.file.is_empty() => return None,
            Ok(size) if size <= self.file.len() => {
                let (packet, rest) = self.file.split_at(size);
                self.file = rest;
                return Some(Ok(packet));
            }
            Ok(_) => CUT_OFF,
            Err(error) => error,
        };
        let length = self.file.len();
        let is_packet = |&at: &usize| size(&self.file[at..]).is_ok_and(|size| size <= length - at);
        let start = (1..length).find(is_packet).unwrap_or(length);
        self.file = &self.file[start..];
        Some(Err(error))
    }
}

/// Decodes packets. Each one has up to 128 samples.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    filters: Vec<Filter>,
}

impl Decoder {
    /// Makes a decoder.
    pub fn new() -> Self {
        Decoder::default()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.filters.clear();
    }

    /// Decodes a packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let header = Header::read(packet)?;
        let packet = packet.get(..header.size()).ok_or(CUT_OFF)?;
        if header.check(packet) != packet[3] {
            return Err(DAMAGED);
        }
        let mut bits = BitReader::new(&packet[HEADER_SIZE..]);
        let (count, bands) = (header.channels(), header.bands);
        let joint = if header.mode == Mode::Joint { bits.bits(bands as u32)? } else { 0 };
        let is_joint = |band: usize| joint >> (bands - 1 - band) & 1 == 1;
        let mut scales = [[0; 8]; 2];
        for scale in scales[..count].iter_mut().flat_map(|scales| &mut scales[..bands]) {
            *scale = bits.bits(4)? as u8;
        }
        let sizes = if header.mode == Mode::Dual {
            [header.share_bits(&scales[..1])[0], header.share_bits(&scales[1..])[0]]
        } else {
            header.share_bits(&scales[..count])
        };

        if self.filters.len() != count || self.filters[0].bands != bands {
            self.filters = vec![Filter::new(bands); count];
        }
        let mut channels = vec![Vec::with_capacity(header.blocks * bands); count];
        for _ in 0..header.blocks {
            let mut samples = [[0.0; 8]; 2];
            for ((samples, sizes), scales) in samples.iter_mut().zip(&sizes).zip(&scales) {
                for ((sample, &size), &scale) in samples.iter_mut().zip(sizes).zip(scales) {
                    if size > 0 {
                        let code = (2 * bits.bits(size)? + 1) as f32;
                        let steps = ((1u32 << size) - 1) as f32;
                        let scale = (1u32 << (scale + 1)) as f32 / 32768.0;
                        *sample = (code / steps - 1.0) * scale;
                    }
                }
            }
            for band in (0..bands).filter(|&band| is_joint(band)) {
                let (sum, difference) = (samples[0][band], samples[1][band]);
                samples[0][band] = sum + difference;
                samples[1][band] = sum - difference;
            }
            let filters = self.filters.iter_mut().zip(&samples);
            for ((filter, samples), output) in filters.zip(&mut channels) {
                filter.join(samples, output);
            }
        }
        Ok(Frame::new(header.sample_rate(), &Speaker::usual(count), channels))
    }
}

/// Joins the bands of a channel.
#[derive(Clone, Debug)]
struct Filter {
    bands: usize,
    /// For each output before the window, how much there is of each band.
    turns: Vec<[f32; 8]>,
    window: Vec<f32>,
    /// What came out of `turns` for the last ten blocks. The newest is number `start`.
    history: Vec<f32>,
    start: usize,
}

impl Filter {
    fn new(bands: usize) -> Self {
        let size = 2 * bands;
        let turn = |k: usize, band: usize| {
            ((2 * band + 1) as f32 * (k as f32 + bands as f32 / 2.0) * PI / size as f32).cos()
        };
        let half: &[f32] = if bands == 4 { &WINDOW_4 } else { &WINDOW_8 };
        let window = |i: usize| {
            let value = if i < half.len() { half[i] } else { half[10 * bands - i] };
            let is_negative = i >= half.len() && i.is_multiple_of(size);
            value * if is_negative { bands as f32 } else { -(bands as f32) }
        };
        Filter {
            bands,
            turns: (0..size).map(|k| std::array::from_fn(|band| turn(k, band))).collect(),
            window: (0..10 * bands).map(window).collect(),
            history: vec![0.0; 10 * size],
            start: 0,
        }
    }

    fn join(&mut self, samples: &[f32; 8], output: &mut Vec<f32>) {
        let (bands, size) = (self.bands, 2 * self.bands);
        self.start = (self.start + 9) % 10;
        let newest = &mut self.history[self.start * size..][..size];
        for (value, turns) in newest.iter_mut().zip(&self.turns) {
            let products = samples[..bands].iter().zip(turns).map(|(sample, turn)| sample * turn);
            *value = products.sum();
        }
        let start = output.len();
        output.resize(start + bands, 0.0);
        for (i, window) in self.window.chunks_exact(bands).enumerate() {
            // Every second block is used from its middle on.
            let block = (self.start + i) % 10 * size + i % 2 * bands;
            let values = &self.history[block..][..bands];
            for ((sample, value), window) in output[start..].iter_mut().zip(values).zip(window) {
                *sample += value * window;
            }
        }
    }
}

/// The first half of the filter for four bands. The second one is the same backwards, but every eighth
/// value has the other sign.
const WINDOW_4: [f32; 21] = [
    0.0,
    0.000_536_548_96,
    0.001_491_883_5,
    0.002_733_709,
    0.003_837_202,
    0.003_892_051_5,
    0.001_865_816_9,
    -0.003_060_123,
    0.010913762,
    0.020_438_509,
    0.028_875_738,
    0.032_193_93,
    0.025_876_781,
    0.006_132_452,
    -0.028_821_727,
    -0.077_646_35,
    0.135_593_28,
    0.194_987_85,
    0.246_636_66,
    0.281_828_2,
    0.294_315_34,
];
/// The same for eight bands, and every sixteenth value.
const WINDOW_8: [f32; 41] = [
    0.0,
    0.000_156_575_39,
    0.000_343_256_43,
    0.000_554_620_23,
    0.000_823_919_5,
    0.001_139_925_1,
    0.001_476_401_7,
    0.001_783_717_3,
    0.002_011_825_3,
    0.002_103_719_9,
    0.001_994_545_6,
    0.001_616_562_8,
    0.000_902_154_5,
    -0.000_178_805_36,
    -0.001_649_731,
    -0.003_497_174_5,
    0.005_659_494_5,
    0.008_029_412,
    0.010_458_444,
    0.012_747_234,
    0.014_652_526,
    0.015_904_56,
    0.016_220_847,
    0.0153184106,
    0.012_937_181,
    0.008_857_575,
    0.002_924_084_4,
    -0.004_915_780_4,
    -0.014_640_408,
    -0.026_109_876,
    -0.039_075_14,
    -0.053_187_303,
    0.067_998_946,
    0.082_984_76,
    0.097_575_39,
    0.111_196_69,
    0.123_264_55,
    0.133_264_42,
    0.140_753_51,
    0.145_389_84,
    0.146_955_07,
];
