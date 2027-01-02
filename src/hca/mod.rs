//! HCA, the newer format of CRI for games. Files can be encrypted.
//!
//! ```no_run
//! let file = std::fs::read("moonforge.hca")?;
//! let hca = audio_tracer::hca::HcaFile::new(&file)?;
//! for frame in hca.frames() {
//!     let frame = frame?;
//!     println!("{} samples for {:?}", frame.len(), frame.speakers());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod cipher;
mod header;
mod tables;

use crate::bits::BitReader;
use crate::crc::crc16;
use crate::dct::Dct4;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use header::{Header, Part};

const DAMAGED: DecodeError = DecodeError::Invalid("an HCA packet is damaged");

/// The lines of a block, and the blocks of a packet.
const LINES: usize = 128;
const BLOCKS: usize = 8;

/// An `.hca` file in memory.
#[derive(Clone, Debug)]
pub struct HcaFile<'a> {
    decoder: Decoder,
    data: &'a [u8],
}

impl<'a> HcaFile<'a> {
    /// Reads the start of a file. It can not be encrypted with a key. If the file is cut off, it has
    /// the sound up to there. A part that is meant to be repeated plays once.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        HcaFile::with_decoder(Decoder::new(file)?, file)
    }

    /// The same for a file that is encrypted with a key. The format can not tell if the key is right.
    /// With a wrong one, most packets give an error, and the others only noise.
    ///
    /// Files that come from an `.awb` file with a number `n` of its own need the key multiplied with
    /// `n << 16 | (!n + 2)`, where the last part has 16 bits.
    pub fn with_key(file: &'a [u8], key: u64) -> Result<Self> {
        HcaFile::with_decoder(Decoder::with_key(file, key)?, file)
    }

    fn with_decoder(decoder: Decoder, file: &'a [u8]) -> Result<Self> {
        let data = &file[decoder.header.size..];
        let size = decoder.header.packets.saturating_mul(decoder.block());
        Ok(HcaFile { data: &data[..size.min(data.len())], decoder })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// The number of samples in each channel.
    pub fn len(&self) -> u64 {
        let packets = self.data.len() / self.decoder.block();
        let header = &self.decoder.header;
        let all = (packets * BLOCKS * LINES) as u64;
        let end = (header.packets * BLOCKS * LINES - header.padding) as u64;
        all.min(end).saturating_sub(header.delay as u64)
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Decodes all packets. After a damaged one, it goes on with the next.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let mut decoder = self.decoder.clone();
        let start = decoder.header.delay;
        let end = start + self.len() as usize;
        let packets = self.data.chunks_exact(decoder.block()).enumerate();
        packets.filter_map(move |(i, packet)| {
            // The encoder adds silence at both ends.
            let at = i * BLOCKS * LINES;
            let (start, end) = (start.saturating_sub(at), end.saturating_sub(at));
            let frame = decoder.decode(packet).map(|mut frame| {
                frame.trim(start, end);
                frame
            });
            (start < BLOCKS * LINES && end > 0).then_some(frame)
        })
    }

    /// Makes a decoder for the packets.
    pub fn decoder(&self) -> Decoder {
        self.decoder.clone()
    }
}

/// Decodes packets, which have 1024 samples.
#[derive(Clone, Debug)]
pub struct Decoder {
    header: Header,
    /// What each byte stands for.
    cipher: [u8; 256],
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
    channels: Vec<Channel>,
    /// For noise in place of quiet lines.
    random: u32,
    transform: Dct4,
}

impl Decoder {
    /// Makes a decoder from the start of a file, which has all settings.
    pub fn new(head: &[u8]) -> Result<Self> {
        Decoder::with_any_key(head, None)
    }

    /// Makes a decoder for packets that are encrypted with a key.
    pub fn with_key(head: &[u8], key: u64) -> Result<Self> {
        Decoder::with_any_key(head, Some(key))
    }

    fn with_any_key(head: &[u8], key: Option<u64>) -> Result<Self> {
        let header = Header::read(head)?;
        let cipher = match (header.cipher, key) {
            (0, _) => std::array::from_fn(|i| i as u8),
            (1, _) => cipher::without_key(),
            (56, Some(key)) => cipher::with_key(key),
            (56, None) => {
                return Err(DecodeError::Unsupported("an encrypted HCA file, without its key"))
            }
            _ => return Err(DecodeError::Unsupported("this kind of encryption in an HCA file")),
        };
        let stored = header.speakers();
        let channels = header.parts().into_iter().map(Channel::new).collect();
        Ok(Decoder {
            header,
            cipher,
            speakers: Speaker::sorted(&stored),
            stored,
            channels,
            random: 1,
            transform: Dct4::new(LINES),
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.header.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The bytes of a packet.
    pub fn block(&self) -> usize {
        self.header.packet_size
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.random = 1;
        for channel in &mut self.channels {
            channel.last = [0.0; LINES];
        }
    }

    /// Decodes a packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let packet =
            packet.get(..self.block()).ok_or(DecodeError::Invalid("an HCA packet is cut off"))?;
        if !packet.starts_with(&[0xff, 0xff]) || crc16(packet) != 0 {
            return Err(DAMAGED);
        }
        let packet: Vec<u8> = packet.iter().map(|&byte| self.cipher[usize::from(byte)]).collect();
        // What is missing at the end is 0.
        let mut bits = Bits(BitReader::new(&packet[2..packet.len() - 2]));
        let noise = (bits.take(9) << 8) as i32 - bits.take(7) as i32;
        for channel in &mut self.channels {
            channel.read_scales(&self.header, noise, &mut bits)?;
        }
        for block in 0..BLOCKS {
            for channel in &mut self.channels {
                channel.read_lines(block, &mut bits);
            }
        }

        let mut output = vec![Vec::with_capacity(BLOCKS * LINES); self.channels.len()];
        for block in 0..BLOCKS {
            for channel in &mut self.channels {
                channel.add_noise(&self.header, block, &mut self.random);
                channel.add_high_lines(&self.header, block);
            }
            self.split_pairs(block);
            for (channel, output) in self.channels.iter_mut().zip(&mut output) {
                channel.finish(block, &mut self.transform, output);
            }
        }
        Ok(Frame::new(self.header.sample_rate, &self.stored, output))
    }

    /// Makes two channels from one in the upper lines of stereo sound.
    fn split_pairs(&mut self, block: usize) {
        let header = &self.header;
        if header.stereo_lines == 0 {
            return;
        }
        let range = header.base_lines..header.total_lines;
        for i in 1..self.channels.len() {
            let [first, second] = &mut self.channels[i - 1..=i] else { continue };
            if second.part != Part::Second {
                continue;
            }
            let share = (14 - second.shares[block].min(14)) as f32 / 7.0;
            let lines = first.lines[block][range.clone()].iter_mut();
            for (a, b) in lines.zip(&mut second.lines[block][range.clone()]) {
                (*a, *b) = (*a * share, *a * (2.0 - share));
                if header.has_sides {
                    let half = std::f32::consts::FRAC_1_SQRT_2;
                    (*a, *b) = ((*a + *b) * half, (*a - *b) * half);
                }
            }
        }
    }
}

/// Reads numbers, which are 0 after the end.
struct Bits<'a>(BitReader<'a>);

impl Bits<'_> {
    fn ahead(&self, count: u32) -> u32 {
        (self.0.ahead() >> 1 >> (63 - count)) as u32
    }

    fn skip(&mut self, count: u32) {
        let count = (count as usize).min(self.0.remaining());
        // There are as many.
        let _ = self.0.skip(count);
    }

    fn take(&mut self, count: u32) -> u32 {
        let value = self.ahead(count);
        self.skip(count);
        value
    }
}

#[derive(Clone, Debug)]
struct Channel {
    part: Part,
    /// How many lines are stored.
    count: usize,
    /// The logarithm of the loudness of each line. The last ones are for groups of high lines.
    scales: [u8; LINES],
    /// How finely each line is stored, and what its numbers are multiplied with.
    finenesses: [u8; LINES],
    gains: [f32; LINES],
    /// How much of a pair is for the first channel, in each block.
    shares: [u8; BLOCKS],
    lines: [[f32; LINES]; BLOCKS],
    /// What the last block adds to the next one.
    last: [f32; LINES],
}

impl Channel {
    fn new((part, count): (Part, usize)) -> Self {
        Channel {
            part,
            count,
            scales: [0; LINES],
            finenesses: [0; LINES],
            gains: [0.0; LINES],
            shares: [0; BLOCKS],
            lines: [[0.0; LINES]; BLOCKS],
            last: [0.0; LINES],
        }
    }

    /// Reads what a packet says about all of its blocks.
    fn read_scales(&mut self, header: &Header, noise: i32, bits: &mut Bits) -> Result<()> {
        let groups = if self.part == Part::Second { 0 } else { header.high_groups };
        // Version 3 stores the groups together with the lines.
        let joined = if header.version > 0x200 { groups } else { 0 };
        let count = self.count + joined;
        if count > LINES {
            return Err(DAMAGED);
        }
        let size = bits.take(3);
        match size {
            0 => self.scales = [0; LINES],
            6.. => self.scales[..count].fill_with(|| bits.take(6) as u8),
            _ => {
                let limit = (1 << size) - 1;
                let mut value = bits.take(6) as i32;
                for (i, scale) in self.scales[..count].iter_mut().enumerate() {
                    if i > 0 {
                        value = match bits.take(size) as i32 {
                            code if code == limit => bits.take(6) as i32,
                            code => value + code - (limit >> 1),
                        };
                        if !(0..64).contains(&value) {
                            return Err(DAMAGED);
                        }
                    }
                    *scale = value as u8;
                }
            }
        }
        for i in 0..joined {
            // The first one is after the last one that was read, and from the packet before.
            self.scales[LINES - 1 - i] = self.scales.get(count - i).copied().unwrap_or(0);
        }

        if self.part == Part::Second {
            self.read_shares(header, bits)?;
        } else if header.version <= 0x200 {
            self.scales[LINES - groups..].fill_with(|| bits.take(6) as u8);
        }

        for i in 0..LINES {
            let scale = if i < self.count { self.scales[i] } else { 0 };
            let heard = i32::from(header.hearing[i]) + ((noise + i as i32) >> 8);
            self.finenesses[i] = match heard + 1 - ((5 * i32::from(scale)) >> 1) {
                _ if scale == 0 => 0,
                place => {
                    let fineness = match place {
                        ..0 => 15,
                        place => tables::FINENESSES.get(place as usize).copied().unwrap_or(0),
                    };
                    fineness.clamp(header.finest.0, header.finest.1)
                }
            };
            let steps = match self.finenesses[i] {
                0 => 1,
                fineness @ 1..8 => 2 * i32::from(fineness) + 1,
                fineness => (1 << (fineness - 3)) - 1,
            };
            let step = if steps == 1 { 1.0 } else { 2.0 / steps as f32 };
            self.gains[i] = tables::power(i32::from(scale) - 63) * std::f32::consts::SQRT_2 * step;
        }
        Ok(())
    }

    fn read_shares(&mut self, header: &Header, bits: &mut Bits) -> Result<()> {
        let mut value = bits.ahead(4) as i32;
        if header.version <= 0x200 {
            // With the highest number, the ones of the last packet stay.
            self.shares[0] = value as u8;
            if value < 15 {
                self.shares.fill_with(|| bits.take(4) as u8);
            }
            return Ok(());
        }
        bits.skip(4);
        if value == 15 {
            self.shares = [7; BLOCKS];
            return Ok(());
        }
        self.shares[0] = value as u8;
        let size = bits.take(2) + 1;
        if size == 4 {
            self.shares[1..].fill_with(|| bits.take(4) as u8);
            return Ok(());
        }
        let limit = (1 << size) - 1;
        for share in &mut self.shares[1..] {
            value = match bits.take(size) as i32 {
                code if code == limit => bits.take(4) as i32,
                code => value + code - (limit >> 1),
            };
            if !(0..16).contains(&value) {
                return Err(DAMAGED);
            }
            *share = value as u8;
        }
        Ok(())
    }

    fn read_lines(&mut self, block: usize, bits: &mut Bits) {
        let lines = &mut self.lines[block];
        lines.fill(0.0);
        let settings = self.finenesses.iter().zip(&self.gains);
        for (line, (&fineness, gain)) in lines[..self.count].iter_mut().zip(settings) {
            let value = match fineness {
                0 => continue,
                1..8 => {
                    let (size, codes) = tables::CODES[usize::from(fineness) - 1];
                    let (value, used) = codes[bits.ahead(size) as usize];
                    bits.skip(used.into());
                    i32::from(value)
                }
                _ => {
                    // The last bit is the sign, and 0 has none.
                    let size = u32::from(fineness) - 4;
                    let code = bits.ahead(size + 1) as i32;
                    bits.skip(if code < 2 { size } else { size + 1 });
                    if code & 1 == 1 {
                        -(code >> 1)
                    } else {
                        code >> 1
                    }
                }
            };
            *line = value as f32 * gain;
        }
    }

    /// Fills lines that are too quiet to be stored with others.
    fn add_noise(&mut self, header: &Header, block: usize, random: &mut u32) {
        if header.finest.0 > 0 || (header.has_sides && self.part != Part::First) {
            return;
        }
        let is_stored = |&i: &usize| self.scales[i] > 0 && self.finenesses[i] > 0;
        // From the last one to the first
        let stored: Vec<usize> = (0..self.count).filter(is_stored).rev().collect();
        if stored.is_empty() {
            return;
        }
        for i in (0..self.count).filter(|&i| self.scales[i] > 0 && self.finenesses[i] == 0) {
            *random = random.wrapping_mul(0x343fd).wrapping_add(0x26_9ec3);
            let from = stored[((*random & 0x7fff) as usize * stored.len()) >> 15];
            let change = i32::from(self.scales[i]) - i32::from(self.scales[from]) - 1;
            self.lines[block][i] = tables::change(change) * self.lines[block][from];
        }
    }

    /// Makes the highest lines from the ones below.
    fn add_high_lines(&mut self, header: &Header, block: usize) {
        if header.group_size == 0 || self.part == Part::Second {
            return;
        }
        let start = header.base_lines + header.stereo_lines;
        // They go backwards, and in the second half of version 3, they stay where they are.
        let moving = header.high_groups >> u32::from(header.version > 0x200);
        let mut from = start;
        let lines = &mut self.lines[block];
        let mut last = start - 1;
        for (i, to) in (start..header.total_lines).enumerate() {
            let group = i / header.group_size;
            if from == 0 {
                break;
            }
            let scale = self.scales[LINES - header.high_groups + group];
            let change = i32::from(scale) - i32::from(self.scales[from - 1]);
            lines[to] = tables::change(change) * lines[from - 1];
            from -= usize::from(group < moving);
            last = to;
        }
        lines[last] = 0.0;
    }

    fn finish(&mut self, block: usize, transform: &mut Dct4, output: &mut Vec<f32>) {
        let lines = &mut self.lines[block];
        transform.run(lines);
        const HALF: usize = LINES / 2;
        let (rising, falling) = tables::WINDOW.split_at(HALF);
        let (first, second) = self.last.split_at_mut(HALF);
        for i in 0..HALF {
            output.push(rising[i] * lines[HALF + i] + first[i]);
        }
        for i in 0..HALF {
            output.push(-falling[i] * lines[LINES - 1 - i] - second[i]);
        }
        for i in 0..HALF {
            first[i] = -falling[HALF - 1 - i] * lines[HALF - 1 - i];
            second[i] = rising[HALF - 1 - i] * lines[i];
        }
    }
}
