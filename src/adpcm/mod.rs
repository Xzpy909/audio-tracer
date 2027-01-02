//! ADPCM, which stores how each sample differs from what the ones before it suggest.
//!
//! WAV, W64, AIFF and CAF files with ADPCM give their sound with
//! [`PcmFile::frames`](crate::pcm::PcmFile::frames) and [`CafFile::frames`](crate::caf::CafFile::frames).
//! This decoder is for packets from other containers.
//!
//! ```
//! use audio_tracer::adpcm::{Decoder, Format};
//! use audio_tracer::Speaker;
//!
//! let format = Format::ima(8, 4);
//! let mut decoder = Decoder::new(format, 22050, &[Speaker::FrontCenter])?;
//! let frame = decoder.decode(&[0x00, 0x40, 0, 0, 0, 0, 0, 0])?;
//! assert_eq!((frame.len(), decoder.samples()), (9, 9));
//! assert_eq!(frame.channels()[0][0], 0.5);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

pub(crate) mod old;

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::BlockDecoder;
use crate::{bits, g726, low_bits};

/// The kinds of ADPCM. They have 4 bits for a sample if nothing else is said.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// The one of Microsoft, with one or two channels. WAV files have the number 2 for it.
    #[non_exhaustive]
    Microsoft {
        /// The bytes of a packet.
        block: usize,
        /// Pairs of factors that follow after the seven usual ones. Nearly all files have none.
        more_factors: Vec<[i16; 2]>,
    },
    /// The one of the IMA as in WAV files, also known as DVI. They have the number 0x11 for it.
    #[non_exhaustive]
    Ima {
        /// The bytes of a packet.
        block: usize,
        /// The bits of a sample: 3 or 4.
        bits: u32,
    },
    /// The same with packets of 64 samples, for the Xbox. WAV files have the number 0x69 for it.
    Xbox,
    /// The one of the IMA as in the files of Apple, where its name is `ima4`.
    Apple,
    /// G.726, the one of telephones, with one channel. With 4 bits it is also known as G.721, and with
    /// 3 or 5 as G.723. That is not G.723.1, which is another format.
    #[non_exhaustive]
    G726 {
        /// The bits of a sample: 2 to 5.
        bits: u32,
        /// Whether the first sample is in the highest bits of a byte. AU files have it in the lowest.
        high_first: bool,
    },
    /// The one of Yamaha for the AICA and other chips, for the Dreamcast and mobile phones. WAV files have
    /// the number 0x20 for it.
    Yamaha,
    /// The one of OKI and Dialogic, with 12 bits for the sound, also in `.vox` files. WAV files have the
    /// numbers 0x10 and 0x17 for it.
    Oki,
    /// The one of Creative for newer sound cards, with the number 0x200 in WAV files.
    Creative,
    /// The older ones of Creative for the Sound Blaster, with one channel. The first byte of the sound is a
    /// whole sample.
    #[non_exhaustive]
    SoundBlaster {
        /// The bits of a sample: 2 to 4. With 3, each third sample has only 2.
        bits: u32,
    },
    /// DK4 of Duck, for the first TrueMotion videos. WAV files have the number 0x61 for it.
    #[non_exhaustive]
    Dk4 {
        /// The bytes of a packet.
        block: usize,
    },
    /// DK3 of Duck, which has two channels and 3 bits for a sample. WAV files have the number 0x62 for it.
    #[non_exhaustive]
    Dk3 {
        /// The bytes of a packet.
        block: usize,
    },
    /// The one of Flash videos, with 2 to 5 bits for a sample. Each packet tells how many.
    Flash,
    /// The one of the PlayStation, with 28 samples in 16 bytes.
    PlayStation,
    /// The one of the GameCube, the Wii and the 3DS, with 14 samples in 8 bytes.
    #[non_exhaustive]
    GameCube {
        /// The factors that a file has for each channel.
        factors: Vec<[[i16; 2]; 8]>,
    },
    /// SDX2 of the 3DO, which has 8 bits for a sample.
    Sdx2,
    /// CBD2 of the 3DO, which has 8 bits for a sample too.
    Cbd2,
}

impl Format {
    /// [`Format::Microsoft`] with packets of this many bytes. `more_factors` are the pairs after the
    /// seven usual ones. Nearly all files have none.
    pub fn microsoft(block: usize, more_factors: Vec<[i16; 2]>) -> Self {
        Format::Microsoft { block, more_factors }
    }

    /// [`Format::Ima`] with packets of this many bytes, and 3 or 4 bits for a sample.
    pub fn ima(block: usize, bits: u32) -> Self {
        Format::Ima { block, bits }
    }

    /// [`Format::G726`] with 2 to 5 bits for a sample. `high_first` tells whether the first sample is in
    /// the highest bits of a byte.
    pub fn g726(bits: u32, high_first: bool) -> Self {
        Format::G726 { bits, high_first }
    }

    /// [`Format::SoundBlaster`] with 2 to 4 bits for a sample.
    pub fn sound_blaster(bits: u32) -> Self {
        Format::SoundBlaster { bits }
    }

    /// [`Format::Dk4`] with packets of this many bytes.
    pub fn dk4(block: usize) -> Self {
        Format::Dk4 { block }
    }

    /// [`Format::Dk3`] with packets of this many bytes.
    pub fn dk3(block: usize) -> Self {
        Format::Dk3 { block }
    }

    /// [`Format::GameCube`] with the factors for each channel.
    pub fn gamecube(factors: Vec<[[i16; 2]; 8]>) -> Self {
        Format::GameCube { factors }
    }

    /// Whether a packet has all that is needed to decode it.
    fn is_alone(&self) -> bool {
        use Format::*;
        matches!(self, Microsoft { .. } | Ima { .. } | Xbox | Dk4 { .. } | Dk3 { .. } | Flash)
    }
}

const CUT_OFF: DecodeError = DecodeError::Invalid("an ADPCM packet is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("an ADPCM packet is damaged");

/// Decodes packets.
#[derive(Clone, Debug)]
pub struct Decoder {
    format: Format,
    sample_rate: u32,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
    /// What was before a packet, which only some formats need.
    states: Vec<Ima>,
    old: Vec<old::State>,
    /// If there was a packet before.
    has_started: bool,
    telephone: g726::State,
}

impl Decoder {
    /// Makes a decoder for channels that are stored in the order of `speakers`.
    pub fn new(format: Format, sample_rate: u32, speakers: &[Speaker]) -> Result<Self> {
        match format {
            _ if speakers.is_empty() => return Err(DecodeError::Invalid("there are no channels")),
            Format::Microsoft { .. } if speakers.len() > 2 => {
                return Err(DecodeError::Unsupported("Microsoft ADPCM with more than two channels"))
            }
            Format::Ima { bits, .. } if !matches!(bits, 3 | 4) => {
                return Err(DecodeError::Unsupported("ADPCM samples of this size"))
            }
            Format::G726 { .. } if speakers.len() > 1 => {
                return Err(DecodeError::Unsupported("G.726 with more than one channel"))
            }
            Format::G726 { bits, .. } if !(2..=5).contains(&bits) => {
                return Err(DecodeError::Unsupported("G.726 samples of this size"))
            }
            Format::SoundBlaster { bits } if !(2..=4).contains(&bits) => {
                return Err(DecodeError::Unsupported("ADPCM samples of this size"))
            }
            Format::SoundBlaster { .. } if speakers.len() != 1 => {
                return Err(DecodeError::Unsupported("this ADPCM with more than one channel"))
            }
            Format::Dk3 { .. } if speakers.len() != 2 => {
                return Err(DecodeError::Unsupported("this ADPCM without two channels"))
            }
            Format::GameCube { ref factors } if factors.len() != speakers.len() => {
                return Err(DecodeError::Invalid("each channel of ADPCM needs its factors"))
            }
            _ => {}
        }
        let states = vec![Ima::default(); speakers.len()];
        let decoder = Decoder {
            format,
            sample_rate,
            stored: speakers.to_vec(),
            speakers: Speaker::sorted(speakers),
            states,
            old: vec![old::State::default(); speakers.len()],
            has_started: false,
            telephone: g726::State::default(),
        };
        if decoder.samples() == 0 {
            return Err(DecodeError::Invalid("the packets of ADPCM are too small"));
        }
        Ok(decoder)
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The bytes of a packet. The last one of a file can have less.
    ///
    /// Some formats have no packets, such as [`Format::G726`] and [`Format::Yamaha`]. This is a size that
    /// fits, and any other is fine too if no sample is in two packets.
    pub fn block(&self) -> usize {
        match self.format {
            Format::Microsoft { block, .. }
            | Format::Ima { block, .. }
            | Format::Dk4 { block }
            | Format::Dk3 { block } => block,
            Format::Xbox => 36 * self.speakers.len(),
            Format::Apple => 34 * self.speakers.len(),
            Format::G726 { bits, .. } => 512 * bits as usize,
            Format::PlayStation => 16 * 64 * self.speakers.len(),
            Format::GameCube { .. } => 8 * 128 * self.speakers.len(),
            _ => 2048 * self.speakers.len(),
        }
    }

    /// The samples of a packet, for each channel.
    pub fn samples(&self) -> usize {
        self.samples_in(self.block())
    }

    /// The samples of a packet that has this many bytes.
    fn samples_in(&self, size: usize) -> usize {
        let channels = self.speakers.len();
        let after_head = |head: usize| size.checked_sub(head * channels);
        let samples = match self.format {
            Format::Microsoft { .. } => after_head(7).map(|size| 2 + 2 * size / channels),
            Format::Ima { bits: 3, .. } => {
                after_head(4).map(|size| 1 + size / (12 * channels) * 32)
            }
            Format::Ima { .. } => after_head(4).map(|size| 1 + size / (4 * channels) * 8),
            // The last four bits are not used.
            Format::Xbox => after_head(4).map(|size| (1 + size / (4 * channels) * 8).min(64)),
            Format::Apple => after_head(34).map(|_| 64),
            Format::G726 { bits, .. } => Some(size * 8 / bits as usize),
            Format::Yamaha | Format::Oki | Format::Creative => Some(2 * size / channels),
            Format::SoundBlaster { bits } => {
                let start = usize::from(!self.has_started);
                size.checked_sub(start)
                    .map(|size| start + size * (8 / bits as usize + bits as usize % 2))
            }
            Format::Dk4 { .. } => after_head(4).map(|size| 1 + 2 * size / channels),
            Format::Dk3 { .. } => Some(old::dk3_length(size)),
            Format::Flash => Some(1),
            Format::PlayStation => Some(size / (16 * channels) * 28),
            Format::GameCube { .. } => {
                let rest = size % (8 * channels) / channels;
                Some(size / (8 * channels) * 14 + rest.saturating_sub(1) * 2)
            }
            Format::Sdx2 | Format::Cbd2 => Some(size / channels),
        };
        samples.unwrap_or(0)
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.states.fill(Ima::default());
        self.old.fill(old::State::default());
        self.has_started = false;
        self.telephone = g726::State::default();
    }

    /// Decodes a packet.
    ///
    /// Some formats, such as [`Format::Apple`] and [`Format::Yamaha`], depend on the packet before. Without
    /// it, the sound is different at first.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let has_packets = self.format.is_alone() || self.format == Format::Apple;
        let packet = if has_packets && self.format != Format::Flash {
            &packet[..packet.len().min(self.block())]
        } else {
            packet
        };
        let length = self.samples_in(packet.len());
        if length == 0 {
            return Err(CUT_OFF);
        }
        let count = self.speakers.len();
        let channels = match &self.format {
            Format::Microsoft { more_factors, .. } => {
                decode_microsoft(packet, self.speakers.len(), length, more_factors)?
            }
            Format::Ima { bits, .. } => decode_ima(packet, self.speakers.len(), length, *bits)?,
            Format::Xbox => decode_ima(packet, self.speakers.len(), length, 4)?,
            Format::Apple => {
                let parts = self.states.iter_mut().zip(packet.chunks_exact(34));
                parts.map(|(state, part)| state.decode_apple(part)).collect::<Result<_>>()?
            }
            &Format::G726 { bits, high_first } => {
                let mut next = |code| self.telephone.next(code as u8, bits);
                let samples = if high_first {
                    let mut reader = bits::BitReader::new(packet);
                    let codes = (0..length).map(|_| reader.bits(bits));
                    codes.map(|code| code.map(&mut next)).collect::<Result<_>>()?
                } else {
                    let mut reader = low_bits::BitReader::new(packet);
                    let codes = (0..length).map(|_| reader.bits(bits));
                    codes.map(|code| code.map(&mut next)).collect::<Result<_>>()?
                };
                vec![samples]
            }
            Format::Yamaha => self.codes(packet, false, old::State::yamaha),
            Format::Oki => self.codes(packet, true, old::State::oki),
            Format::Creative => self.codes(packet, true, old::State::creative),
            &Format::SoundBlaster { bits } => {
                let state = &mut self.old[0];
                let mut samples = Vec::with_capacity(length);
                let start = usize::from(!self.has_started);
                if start == 1 {
                    state.last = (i32::from(packet[0]) - 128) * 128;
                    samples.push(state.last * 2);
                }
                for &byte in &packet[start..] {
                    match bits {
                        4 => samples
                            .extend([byte >> 4, byte & 15].map(|x| state.sound_blaster(x, 4, 0))),
                        3 => {
                            samples.extend(
                                [byte >> 5, byte >> 2 & 7].map(|x| state.sound_blaster(x, 3, 0)),
                            );
                            samples.push(state.sound_blaster(byte & 3, 2, 0));
                        }
                        _ => samples
                            .extend([6, 4, 2, 0].map(|i| state.sound_blaster(byte >> i & 3, 2, 2))),
                    }
                }
                vec![samples]
            }
            Format::Dk4 { .. } => {
                let (heads, codes) = packet.split_at(4 * count);
                let mut channels = Vec::new();
                for (head, state) in heads.chunks_exact(4).zip(&mut self.old) {
                    let last = i16::from_le_bytes([head[0], head[1]]).into();
                    *state =
                        old::State { last, before: 0, step: Ima::new(last, head[2])?.step.into() };
                    channels.push(vec![last]);
                }
                for (channel, more) in
                    channels.iter_mut().zip(self.codes(codes, true, old::State::duck))
                {
                    channel.extend(more);
                }
                channels
            }
            Format::Dk3 { .. } => old::decode_dk3(packet)?,
            Format::Flash => old::decode_flash(packet, count)?,
            Format::PlayStation => {
                let mut channels = vec![Vec::with_capacity(length); count];
                for blocks in packet.chunks_exact(16 * count) {
                    for (i, block) in blocks.chunks_exact(16).enumerate() {
                        self.old[i].playstation(block, &mut channels[i])?;
                    }
                }
                channels
            }
            Format::GameCube { factors } => {
                let mut channels = vec![Vec::with_capacity(length); count];
                for blocks in packet.chunks(8 * count) {
                    for (i, block) in
                        blocks.chunks_exact((blocks.len() / count).max(1)).take(count).enumerate()
                    {
                        self.old[i].gamecube(block, &factors[i], &mut channels[i]);
                    }
                }
                channels
            }
            Format::Sdx2 | Format::Cbd2 => {
                let is_cube = self.format == Format::Cbd2;
                let states = self.old.iter_mut().enumerate();
                let codes = |i: usize| packet[..length * count].iter().skip(i).step_by(count);
                states
                    .map(|(i, x)| codes(i).map(|&code| x.power(code, is_cube)).collect())
                    .collect()
            }
        };
        self.has_started = true;
        Ok(Frame::from_whole(self.sample_rate, &self.stored, &channels, 16))
    }
}

impl Decoder {
    /// Decodes codes with 4 bits, where the channels take turns.
    fn codes(
        &mut self,
        data: &[u8],
        high_first: bool,
        next: impl Fn(&mut old::State, u8) -> i32,
    ) -> Vec<Vec<i32>> {
        let count = self.old.len();
        let length = 2 * data.len() / count;
        let code = |i: usize| data[i / 2] >> if (i % 2 == 1) == high_first { 0 } else { 4 } & 15;
        let states = self.old.iter_mut().enumerate();
        states
            .map(|(i, state)| (0..length).map(|k| next(state, code(k * count + i))).collect())
            .collect()
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    fn stored_speakers(&self) -> &[Speaker] {
        &self.stored
    }

    fn block(&self) -> usize {
        Decoder::block(self)
    }

    fn samples_in(&self, size: usize) -> usize {
        Decoder::samples_in(self, size)
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}

fn limit(sample: i32) -> i32 {
    sample.clamp(-0x8000, 0x7fff)
}

/// The usual factors for the last sample and the one before it.
const FACTORS: [[i16; 2]; 7] =
    [[256, 0], [512, -256], [0, 0], [192, 64], [240, 0], [460, -208], [392, -232]];

/// How the size of the steps changes after each code.
const GROWTH: [i32; 16] =
    [230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230];

fn decode_microsoft(
    packet: &[u8],
    count: usize,
    length: usize,
    more_factors: &[[i16; 2]],
) -> Result<Vec<Vec<i32>>> {
    let (head, codes) = packet.split_at(7 * count);
    let number = |place: usize, channel: usize| {
        let at = count * (1 + 2 * place) + 2 * channel;
        i32::from(i16::from_le_bytes([head[at], head[at + 1]]))
    };
    let mut channels = Vec::with_capacity(count);
    for (channel, &kind) in head[..count].iter().enumerate() {
        let factors = FACTORS.iter().chain(more_factors).nth(kind.into());
        let [a, b] = factors.ok_or(DAMAGED)?.map(i32::from);
        let mut step = number(0, channel);
        let (mut last, mut before) = (number(1, channel), number(2, channel));
        let mut samples = Vec::with_capacity(length);
        samples.extend([before, last]);
        for i in (channel..).step_by(count).take(length - 2) {
            // The upper four bits come first.
            let code = codes[i / 2] >> (4 * (1 - i % 2)) & 15;
            let change = i32::from((code << 4) as i8 >> 4);
            let prediction = (last * a).wrapping_add(before * b) / 256;
            before = last;
            last = limit(prediction + change * step);
            step = ((step * GROWTH[usize::from(code)]) >> 8).clamp(16, i32::MAX / 768);
            samples.push(last);
        }
        channels.push(samples);
    }
    Ok(channels)
}

fn decode_ima(packet: &[u8], count: usize, length: usize, bits: u32) -> Result<Vec<Vec<i32>>> {
    let (heads, codes) = packet.split_at(4 * count);
    let mut channels = Vec::with_capacity(count);
    for (channel, head) in heads.chunks_exact(4).enumerate() {
        let value = i16::from_le_bytes([head[0], head[1]]).into();
        let mut state = Ima::new(value, head[2])?;
        let mut samples = Vec::with_capacity(length + 7);
        samples.push(value);
        // The channels take turns with 4 bytes each.
        let mut parts = codes.chunks_exact(4).skip(channel).step_by(count);
        if bits == 4 {
            for part in parts {
                samples.extend(
                    part.iter()
                        .flat_map(|byte| [byte & 15, byte >> 4])
                        .map(|code| state.next(code, 4)),
                );
            }
        } else {
            // Three such parts have 32 codes, with the lowest bits first.
            while let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) {
                let bytes = [a, b, c].into_iter().flatten().rev();
                let all = bytes.fold(0u128, |all, &byte| all << 8 | u128::from(byte));
                samples.extend((0..32).map(|i| state.next((all >> (3 * i)) as u8 & 7, 3)));
            }
        }
        samples.truncate(length);
        channels.push(samples);
    }
    Ok(channels)
}

/// What a channel knows from the samples before.
#[derive(Clone, Copy, Debug, Default)]
struct Ima {
    value: i32,
    /// The place in [`STEPS`].
    step: u8,
}

impl Ima {
    fn new(value: i32, step: u8) -> Result<Self> {
        if usize::from(step) < STEPS.len() {
            Ok(Ima { value, step })
        } else {
            Err(DAMAGED)
        }
    }

    #[inline]
    fn next(&mut self, code: u8, bits: u32) -> i32 {
        let step = STEPS[usize::from(self.step)];
        let sign = 1 << (bits - 1);
        // Each part is rounded on its own.
        let parts = (0..bits - 1).filter(|i| code >> i & 1 == 1).map(|i| step >> (bits - 2 - i));
        let change = (step >> (bits - 1)) + parts.sum::<i32>();
        let size = usize::from(code & (sign - 1));
        self.value =
            limit(if code & sign == 0 { self.value + change } else { self.value - change });
        let growth =
            if bits == 3 { [-1, -1, 1, 2][size] } else { [-1, -1, -1, -1, 2, 4, 6, 8][size] };
        self.step = self.step.saturating_add_signed(growth).min(STEPS.len() as u8 - 1);
        self.value
    }

    /// Decodes the 34 bytes of a channel.
    fn decode_apple(&mut self, part: &[u8]) -> Result<Vec<i32>> {
        let head = i16::from_be_bytes([part[0], part[1]]);
        let start = Ima::new((head & !0x7f).into(), head as u8 & 0x7f)?;
        // There are only 9 bits for the last sample, so the decoder goes on with its own if it can.
        if start.step != self.step || (start.value - self.value).abs() > 0x7f {
            *self = start;
        }
        let codes = part[2..].iter().flat_map(|byte| [byte & 15, byte >> 4]);
        Ok(codes.map(|code| self.next(code, 4)).collect())
    }
}

pub(crate) const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
