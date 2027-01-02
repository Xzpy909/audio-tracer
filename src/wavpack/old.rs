//! WavPack before version 4. It is a WAV file whose samples were replaced, without any packets.

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::low_bits::BitReader;

const NOT_OLD: DecodeError = DecodeError::Invalid("this is not WavPack before version 4");
const DAMAGED: DecodeError = DecodeError::Invalid("the sound of an old WavPack file is damaged");

const LAYOUT: Layout = Layout { order: Order::Little, name: 4, size: 4, counted: 0, align: 2 };

/// How many samples a frame has.
const FRAME_SAMPLES: u64 = 4096;

/// The flags of version 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Flags(u16);

impl Flags {
    const MONO: u16 = 1;
    const FAST: u16 = 2;
    /// Filters with more than one pass
    const HIGH: u16 = 0x10;
    const THREE_BYTES: u16 = 0x20;
    const OVER_20_BITS: u16 = 0x40;
    /// The correction changes the next sample.
    const SHAPED: u16 = 0x100;
    /// Newer codes for samples with filters
    const NEW_HIGH: u16 = 0x400;
    const NOT_EXTREME: u16 = 0x800;
    /// Passes that go from one channel to the other
    const CROSSED: u16 = 0x1000;
    const NEW_PASSES: u16 = 0x2000;
    const JOINT: u16 = 0x4000;
    const EXTREME: u16 = 0x8000;
    /// These have no meaning in a file.
    const UNKNOWN: u16 = 0x288;

    fn has(self, flags: u16) -> bool {
        self.0 & flags != 0
    }
}

/// What the start of a file says.
#[derive(Clone, Copy, Debug)]
struct Header {
    sample_rate: u32,
    channels: usize,
    /// The samples in each channel.
    length: u64,
    version: u16,
    flags: Flags,
    /// The most bits for a sample in a file with a loss, or how many bits there are on average. It is 0
    /// if nothing is lost.
    bits: u32,
    shift: u32,
    /// The checksums without and with the correction. Only version 3 has them.
    checks: Option<[u32; 2]>,
}

impl Header {
    /// Reads the start of a file, and gives the data after it.
    fn read(file: &[u8]) -> Result<(Self, &[u8])> {
        if !file.starts_with(b"RIFF") || file.get(8..12) != Some(b"WAVE") {
            return Err(NOT_OLD);
        }
        let mut format = None;
        for chunk in LAYOUT.chunks(&file[12..]) {
            if chunk.name == b"fmt " {
                format = Some(chunk.data);
            } else if chunk.name == b"data" {
                let format = format.ok_or(NOT_OLD)?;
                // The size is the one of the samples before they were compressed.
                let start = chunk.data.as_ptr() as usize - file.as_ptr() as usize;
                let size = Order::Little.field(file, start - 4, 4).unwrap_or(0);
                return Self::read_parts(format, size, &file[start..]);
            }
        }
        Err(NOT_OLD)
    }

    fn read_parts<'a>(format: &[u8], size: u64, data: &'a [u8]) -> Result<(Self, &'a [u8])> {
        let number = |data, start, size| Order::Little.field(data, start, size).ok_or(NOT_OLD);
        if !data.starts_with(b"wvpk") {
            return Err(NOT_OLD);
        }
        let channels = number(format, 2, 2)? as usize;
        let sample_rate = number(format, 4, 4)? as u32;
        let depth = number(format, 14, 2)?;
        let version = number(data, 8, 2)? as u16;
        let is_usual = number(format, 0, 2)? == 1 && (16..=24).contains(&depth);
        if !is_usual || !matches!(channels, 1 | 2) || sample_rate == 0 {
            return Err(DecodeError::Invalid("the format of an old WavPack file is not possible"));
        }
        let bytes = if depth > 16 { 3 } else { 2 };
        let mut header = Header {
            sample_rate,
            channels,
            length: size / channels as u64 / bytes,
            version,
            flags: Flags(if channels == 1 { Flags::MONO } else { 0 }),
            bits: 0,
            shift: 0,
            checks: None,
        };
        let skipped = match version {
            1 if channels == 2 => 10,
            1 => return Err(DecodeError::Unsupported("WavPack 1 with one channel")),
            2 => {
                header.bits = number(data, 10, 2)? as u32;
                12
            }
            3 => {
                header.bits = number(data, 10, 2)? as u32;
                header.flags = Flags(number(data, 12, 2)? as u16);
                header.shift = number(data, 14, 2)? as u32;
                header.checks = Some([number(data, 20, 4)? as u32, number(data, 24, 4)? as u32]);
                header.check_flags()?;
                36
            }
            _ => return Err(NOT_OLD),
        };
        if version < 3 && depth > 16 || header.shift > 23 || header.bits > 0x7fff {
            return Err(DecodeError::Unsupported("this kind of old WavPack files"));
        }
        Ok((header, data.get(skipped..).ok_or(NOT_OLD)?))
    }

    fn check_flags(&mut self) -> Result<()> {
        let flags = self.flags;
        if flags.has(Flags::MONO) != (self.channels == 1) {
            return Err(DAMAGED);
        }
        if !flags.has(Flags::EXTREME) {
            self.flags.0 &= !Flags::CROSSED;
            return Ok(());
        }
        let is_mixed = flags.has(Flags::NEW_HIGH) && flags.has(Flags::FAST | Flags::HIGH);
        let has_loss = self.bits > 0;
        if flags.has(Flags::UNKNOWN) || has_loss && (is_mixed || flags.has(Flags::CROSSED)) {
            return Err(DecodeError::Unsupported("this kind of old WavPack files"));
        }
        if flags.has(Flags::NOT_EXTREME) {
            self.flags.0 &= !(Flags::EXTREME | Flags::NOT_EXTREME);
        }
        Ok(())
    }

    fn bytes(&self) -> u32 {
        if self.flags.has(Flags::THREE_BYTES) {
            3
        } else {
            2
        }
    }

    /// How the samples are stored.
    fn mode(&self) -> Mode {
        let flags = self.flags;
        let has_loss = self.bits > 0;
        if self.version < 3 || flags.has(Flags::FAST) {
            Mode::Fast
        } else if flags.has(Flags::HIGH) || has_loss && flags.has(Flags::NEW_HIGH) {
            Mode::High
        } else {
            Mode::Normal
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The next sample is expected where the last two point to.
    Fast,
    /// The same, but how far it goes there changes.
    Normal,
    /// Filters with many passes
    High,
}

/// A `.wv` file from before version 4 in memory.
///
/// Files with the ending `.wv` that start with `RIFF` are like this. Files that were made from samples
/// without the start of a WAV file are not supported.
#[derive(Clone, Debug)]
pub struct OldWavPackFile<'a> {
    header: Header,
    speakers: Vec<Speaker>,
    data: &'a [u8],
    correction: Option<&'a [u8]>,
}

impl<'a> OldWavPackFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let (header, data) = Header::read(file)?;
        let speakers = Speaker::usual(header.channels);
        Ok(OldWavPackFile { header, speakers, data, correction: None })
    }

    /// Takes a file with a loss and its correction, which ends with `.wvc`. The result has no loss.
    pub fn with_correction(file: &'a [u8], correction: &'a [u8]) -> Result<Self> {
        let file = Self::new(file)?;
        let Header { bits, flags, .. } = file.header;
        if bits == 0 || !flags.has(Flags::NEW_HIGH) || file.header.mode() != Mode::High {
            return Err(DecodeError::Invalid("this WavPack file can not have a correction"));
        }
        Ok(OldWavPackFile { correction: Some(correction), ..file })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.header.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The number of samples in each channel.
    pub fn len(&self) -> u64 {
        self.header.length
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.header.length == 0
    }

    /// Decodes the file. A frame has up to 4096 samples.
    ///
    /// If something is damaged, there is an error, and the rest can not be decoded. A wrong checksum
    /// gives an error at the end.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let mut state = State::new(self);
        let mut left = self.header.length;
        let mut error = None;
        std::iter::from_fn(move || {
            if let Some(error) = error.take() {
                return Some(Err(error));
            }
            if left == 0 {
                return None;
            }
            let mut channels = vec![Vec::new(); self.header.channels];
            for _ in 0..left.min(FRAME_SAMPLES) {
                match state.next() {
                    Ok(samples) => {
                        channels.iter_mut().zip(samples).for_each(|(c, sample)| c.push(sample));
                        left -= 1;
                    }
                    Err(problem) => {
                        left = 0;
                        error = Some(problem);
                        break;
                    }
                }
            }
            if left == 0 && error.is_none() && !state.is_right() {
                error = Some(DecodeError::Invalid("the checksum of an old WavPack file is wrong"));
            }
            match error.take_if(|_| channels[0].is_empty()) {
                Some(error) => Some(Err(error)),
                None => Some(Ok(Frame::new(self.header.sample_rate, &self.speakers, channels))),
            }
        })
    }
}

/// The passes of the filters in the order in which they are undone. The numbers say how many samples
/// they look back. The ones below 0 look at the other channel.
const EXTREME_PASSES: [i8; 18] = [3, 2, 1, 4, 7, 5, 8, -2, 6, 3, 2, 1, -1, 4, 2, 1, 1, 1];
const NEW_PASSES: [i8; 7] = [-2, 1, 2, -1, 1, 1, 1];
const PASSES: [i8; 4] = [1; 4];

/// A pass of the filters.
#[derive(Clone, Default)]
struct Pass {
    back: i8,
    weights: [i32; 2],
    /// The last 8 samples of each channel.
    history: [[i32; 8]; 2],
}

/// What the weight of a pass can be, and how it counts.
#[derive(Clone, Copy)]
struct Weights {
    /// A weight of 1 is this shift.
    shift: u32,
    least: i32,
    /// Files with a loss calculate with two parts of a number, so that it does not get too large.
    has_parts: bool,
}

impl Weights {
    fn apply(self, weight: i32, sample: i32) -> i32 {
        if self.has_parts {
            let low = (sample & 0xffff).wrapping_mul(weight) >> 7;
            let high = ((sample & !0xffff) >> 7).wrapping_mul(weight);
            return low.wrapping_add(high).wrapping_add(1) >> 1;
        }
        let half = 1 << (self.shift - 1);
        weight.wrapping_mul(sample).wrapping_add(half) >> self.shift
    }

    fn update(self, weight: &mut i32, source: i32, result: i32) {
        if source != 0 && result != 0 {
            let step = if source ^ result >= 0 { 1 } else { -1 };
            *weight = (*weight + step).clamp(self.least, 1 << self.shift);
        }
    }

    /// Adds what a pass expects from `source` to a sample, and learns from that.
    fn undo(self, weight: &mut i32, source: i32, sample: &mut i32) {
        let expected = self.apply(*weight, source);
        self.update(weight, source, *sample);
        *sample = sample.wrapping_add(expected);
    }
}

/// How large the samples were. What is stored differs, and the order of the channels does too.
#[derive(Clone, Default)]
struct Levels {
    sum: i32,
    left: i32,
    right: i32,
    difference: i32,
}

impl Levels {
    fn learn(&mut self, left: i32, right: i32) {
        let hear = |level: &mut i32, sample: i32| {
            *level = level.wrapping_sub(*level >> 8).wrapping_add(sample.wrapping_abs());
        };
        hear(&mut self.sum, left.wrapping_add(right) >> 1);
        hear(&mut self.left, left);
        hear(&mut self.right, right);
        hear(&mut self.difference, left.wrapping_sub(right));
    }

    /// Finds the two channels in the difference between them and a second number.
    fn split(&self, difference: i32, second: i32) -> (i32, i32) {
        if self.sum <= self.right && self.sum <= self.left {
            from_mean(difference, second)
        } else if self.left <= self.right {
            (second, second.wrapping_sub(difference))
        } else {
            (difference.wrapping_add(second), second)
        }
    }

    /// The same for the newer codes, where the first number can also be a channel.
    fn split_new(&self, first: i32, second: i32) -> (i32, i32) {
        let is_right = self.right > self.left;
        let most = self.left.max(self.right);
        let both = self.left.wrapping_add(self.right);
        if both < self.sum.wrapping_add(self.difference) && most < self.difference {
            return if is_right { (second, first) } else { (first, second) };
        }
        if self.sum < self.left.min(self.right) {
            from_mean(first, second)
        } else if is_right {
            (second, second.wrapping_sub(first))
        } else {
            (first.wrapping_add(second), second)
        }
    }
}

/// Makes the channels from their difference and their mean, which has lost its last bit.
fn from_mean(difference: i32, mean: i32) -> (i32, i32) {
    let sum = mean << 1 | difference & 1;
    (sum.wrapping_add(difference) >> 1, sum.wrapping_sub(difference) >> 1)
}

/// The simple filter that looks at the last two samples.
#[derive(Clone, Copy, Default)]
struct Slope {
    sample: i32,
    change: i32,
    weight: i32,
}

impl Slope {
    /// Goes on as before, with a change.
    fn bend(&mut self, number: i32) -> i32 {
        self.change = self.change.wrapping_add(number);
        self.sample = self.sample.wrapping_add(self.change);
        self.sample
    }

    /// Goes on, but only for a part of the way.
    fn bend_with_weight(&mut self, number: i32) -> i32 {
        let expected = self.change.wrapping_mul(self.weight).wrapping_add(128) >> 8;
        let step = if (self.change >= 0) == (number > 0) { 1 } else { -1 };
        self.weight = (self.weight + step).clamp(0, 256);
        self.change = expected.wrapping_add(number);
        self.sample = self.sample.wrapping_add(self.change);
        self.sample
    }
}

struct State<'a> {
    header: Header,
    mode: Mode,
    bits: BitReader<'a>,
    correction: Option<BitReader<'a>>,
    numbers: Numbers,
    levels: Levels,
    slopes: [Slope; 2],
    passes: Vec<Pass>,
    weights: Weights,
    /// Which sample of the history of the passes is next
    place: usize,
    /// What the last correction was. It is for the next sample.
    errors: [i32; 2],
    /// The lowest bits of samples with more than 20 bits, and how often they were the same.
    low_bits: u32,
    repeats: u32,
    sum: u32,
}

impl<'a> State<'a> {
    fn new(file: &OldWavPackFile<'a>) -> Self {
        let header = file.header;
        let flags = header.flags;
        let passes: &[i8] = if flags.has(Flags::EXTREME) {
            &EXTREME_PASSES
        } else if flags.has(Flags::NEW_PASSES) {
            &NEW_PASSES
        } else {
            &PASSES
        };
        let passes = passes.iter().filter(|&&back| back > 0 || flags.has(Flags::CROSSED));
        let has_loss = header.bits > 0;
        let shift = if flags.has(Flags::EXTREME) && !has_loss { 9 } else { 8 };
        let is_signed = flags.has(Flags::NEW_PASSES) || has_loss && flags.has(Flags::EXTREME);
        let least = if is_signed { -1 << shift } else { 0 };
        State {
            header,
            mode: header.mode(),
            bits: BitReader::new(file.data),
            correction: file.correction.map(BitReader::new),
            numbers: Numbers::default(),
            levels: Levels::default(),
            slopes: [Slope::default(); 2],
            passes: passes.map(|&back| Pass { back, ..Pass::default() }).collect(),
            weights: Weights { shift, least, has_parts: has_loss },
            place: 0,
            errors: [0; 2],
            low_bits: 0,
            repeats: 0,
            sum: 0,
        }
    }

    /// Whether the checksum at the end is right, if there is one.
    fn is_right(&self) -> bool {
        let which = usize::from(self.correction.is_some());
        self.header.checks.is_none_or(|checks| checks[which] == self.sum)
    }

    /// Decodes the next sample of each channel.
    fn next(&mut self) -> Result<[f32; 2]> {
        let channels = self.header.channels;
        let flags = self.header.flags;
        let has_loss = self.header.bits > 0;
        let is_mono = channels == 1;

        let mut numbers = [0; 2];
        let mut corrections = [0; 2];
        for (i, number) in numbers[..channels].iter_mut().enumerate() {
            *number = self.read_number(i, &mut corrections[i])?;
        }

        // Two channels are mostly stored as their difference and something else.
        let is_crossed = self.mode == Mode::High && flags.has(Flags::CROSSED);
        if !is_mono && self.mode == Mode::Fast && (!has_loss || self.header.version < 3) {
            // Here the mean comes first.
            numbers = from_mean(numbers[1], numbers[0]).into();
        } else if !is_mono && !has_loss && !is_crossed {
            let [first, second] = numbers;
            let is_new = self.mode == Mode::High && flags.has(Flags::NEW_HIGH);
            let (left, right) = if is_new {
                self.levels.split_new(first, second)
            } else {
                self.levels.split(first, second)
            };
            self.levels.learn(left, right);
            numbers = if self.mode == Mode::High && flags.has(Flags::JOINT) {
                [left.wrapping_sub(right), left.wrapping_add(right) >> 1]
            } else {
                [left, right]
            };
        }

        let slopes = numbers.iter_mut().zip(&mut self.slopes);
        match self.mode {
            Mode::Fast => slopes.for_each(|(number, slope)| *number = slope.bend(*number)),
            Mode::Normal => {
                slopes.for_each(|(number, slope)| *number = slope.bend_with_weight(*number))
            }
            Mode::High => {
                self.undo_passes(&mut numbers);
                if self.correction.is_some() {
                    for (i, number) in numbers.iter_mut().enumerate() {
                        *number = number.wrapping_add(corrections[i]).wrapping_add(self.errors[i]);
                        if flags.has(Flags::SHAPED) {
                            self.errors[i] = corrections[i].wrapping_neg();
                        }
                    }
                }
                if flags.has(Flags::JOINT) && !is_mono {
                    numbers = from_mean(numbers[0], numbers[1]).into();
                }
            }
        }
        self.finish(numbers)
    }

    fn undo_passes(&mut self, samples: &mut [i32; 2]) {
        let weights = self.weights;
        let channels = self.header.channels;
        for pass in &mut self.passes {
            let Pass { back, weights: [first, second], history } = pass;
            // With one channel, all passes are for that one.
            if *back > 0 || channels == 1 {
                let next = (self.place as i32 + i32::from(*back)).rem_euclid(8) as usize;
                for (i, weight) in [first, second].into_iter().enumerate().take(channels) {
                    weights.undo(weight, history[i][self.place], &mut samples[i]);
                    history[i][next] = samples[i];
                }
                continue;
            }
            // One channel uses the last sample of the other one, which then uses the new one.
            let (a, b) = if *back == -1 { (0, 1) } else { (1, 0) };
            weights.undo(first, history[0][0], &mut samples[a]);
            let source = samples[a];
            weights.undo(second, source, &mut samples[b]);
            history[0][0] = samples[b];
        }
        self.place = (self.place + 1) % 8;
    }

    /// Adds the lowest bits, limits the sample and counts it for the checksum.
    fn finish(&mut self, mut samples: [i32; 2]) -> Result<[f32; 2]> {
        let Header { flags, channels, bits, mut shift, .. } = self.header;
        let samples = &mut samples[..channels];
        if bits == 0 && flags.has(Flags::OVER_20_BITS) && self.header.version == 3 {
            let size = 4 * channels as u32;
            if self.mode == Mode::Fast {
                self.low_bits = self.bits.bits(size)?;
            } else if self.repeats < 8 || !self.bits.flag()? {
                let low_bits = self.bits.bits(size)?;
                self.repeats = if low_bits == self.low_bits { self.repeats + 1 } else { 0 };
                self.low_bits = low_bits;
            }
            for (i, sample) in samples.iter_mut().rev().enumerate() {
                *sample = *sample << 4 | (self.low_bits >> (4 * i) & 15) as i32;
            }
            shift = 0;
        }
        for sample in samples.iter() {
            self.sum = self.sum.wrapping_mul(3).wrapping_add(*sample as u32);
        }
        let size = 8 * self.header.bytes() - 1;
        let mut output = [0.0; 2];
        for (i, sample) in samples.iter_mut().enumerate() {
            if bits > 0 && self.correction.is_none() {
                // Something that is a bit off can be too loud.
                let most = ((1 << size) - 1) >> shift;
                *sample = (*sample).clamp(!most, most);
                if self.header.version < 3 {
                    self.slopes[i].sample = *sample;
                }
            }
            output[i] = (*sample << shift) as f32 / (1u32 << size) as f32;
        }
        Ok(output)
    }

    /// Reads the number that is stored for the next sample of a channel.
    fn read_number(&mut self, channel: usize, correction: &mut i32) -> Result<i32> {
        let Header { version, flags, .. } = self.header;
        let has_loss = self.header.bits > 0;
        let numbers = &mut self.numbers;
        let bits = &mut self.bits;
        if version < 3 {
            numbers.read_two(bits, channel, self.header.bits)
        } else if self.mode != Mode::High || has_loss && !flags.has(Flags::NEW_HIGH) {
            numbers.read_three(bits, channel, self.header.bits)
        } else if has_loss {
            if channel == 0 {
                numbers.share_bits(&self.header);
            }
            let (number, more) = numbers.read_with_loss(bits, channel, self.correction.as_mut())?;
            *correction = more;
            Ok(number)
        } else if flags.has(Flags::NEW_HIGH) {
            let has_runs = flags.has(Flags::EXTREME) && !flags.has(Flags::OVER_20_BITS);
            numbers.read_new(bits, channel, has_runs)
        } else {
            numbers.read_blocks(bits, channel)
        }
    }
}

/// What is known from the numbers before. Each kind of codes only uses a part of this.
#[derive(Clone, Default)]
struct Numbers {
    channels: [Channel; 2],
    /// How many numbers from here are 0.
    zeros: u32,
}

#[derive(Clone, Default)]
struct Channel {
    /// How many bits the numbers have on average.
    size: i32,
    /// For version 2: how many bits the last one had, and how this changed.
    last_size: i32,
    last_change: i32,
    /// For blocks with 128 numbers.
    block_size: i32,
    block_place: u32,
    /// How large the numbers and the parts of them are.
    means: [u32; 3],
    /// For samples with a loss: the same over a short and over a long time, and the bits that can be
    /// used.
    fast_mean: u32,
    slow_mean: u32,
    share: i32,
}

/// Counts how many bits are 1. Too many are only possible in damaged files.
fn read_ones(bits: &mut BitReader, limit: u32) -> Result<u32> {
    match bits.ones()? {
        ones if ones < limit => Ok(ones),
        _ => Err(DAMAGED),
    }
}

/// Reads the sign of a number, which 0 does not have.
fn read_sign(bits: &mut BitReader, number: u32) -> Result<i32> {
    let is_negative = number != 0 && bits.flag()?;
    Ok(if is_negative { (number as i32).wrapping_neg() } else { number as i32 })
}

/// Reads how many bits the number has, and then the number without its first bit.
fn read_long(bits: &mut BitReader) -> Result<u32> {
    match read_ones(bits, 33)? {
        size @ 0..2 => Ok(size),
        size => Ok(bits.bits(size - 1)? | 1 << (size - 1)),
    }
}

/// How many bits a number has.
fn size_of(number: u32) -> u32 {
    u32::BITS - number.leading_zeros()
}

/// The logarithm of a number with 8 bits after the point. Between the powers of two, it is a straight
/// line.
fn to_log(number: u32) -> i32 {
    let number = u64::from(number) + u64::from(number >> 9);
    let size = u64::BITS - number.leading_zeros();
    (size << 8) as i32 + (number << 9 >> size & 0xff) as i32
}

/// Makes a mean a bit closer to a number.
fn learn(mean: &mut u32, shift: u32, number: u32) {
    let old = mean.wrapping_add(1 << (shift - 1)) >> shift;
    *mean = mean.wrapping_sub(old).wrapping_add(number);
}

impl Numbers {
    /// The codes of version 1 and 2, which say how many bits more or less a number has than the last
    /// one. With a loss, only the highest bits are stored.
    fn read_two(&mut self, bits: &mut BitReader, channel: usize, most: u32) -> Result<i32> {
        let code = 2 * read_ones(bits, 25)? as i32 + i32::from(bits.flag()?);
        let channel = &mut self.channels[channel];
        let mut change = (code + 1) / 2;
        if code & 1 == 1 {
            // The other direction than the last time
            if channel.last_change > 0 {
                change = -change;
            }
            channel.last_change = change;
        } else if channel.last_change <= 0 {
            change = -change;
        }
        channel.last_size += change;
        let size = match channel.last_size {
            0 => return Ok(0),
            size @ 1..=20 => size as u32,
            _ => return Err(DAMAGED),
        };
        let mut number = 1 << (size - 1);
        for i in 0..size - 1 {
            // The lowest bits come first, and are left out.
            if (most == 0 || size - 1 - i < most) && bits.flag()? {
                number |= 1 << i;
            }
        }
        read_sign(bits, number)
    }

    /// The same for version 3, where it is compared with the average.
    fn read_three(&mut self, bits: &mut BitReader, channel: usize, most: u32) -> Result<i32> {
        let mut code = read_ones(bits, 72)? as i32;
        if code > 0 || bits.flag()? {
            code += 1;
        }
        let change = if (code + 1) % 3 == 0 { (code + 1) / 3 } else { code / 3 - code };
        let mean = &mut self.channels[channel].size;
        let size = (*mean >> 8) + 1 + change;
        *mean += (size << 3) - ((*mean + 16) >> 5);
        let size = match size {
            0 => return Ok(0),
            1..=24 => size as u32,
            _ => return Err(DAMAGED),
        };
        let stored = if most > 0 { size.min(most) } else { size };
        // The first bit of a number is always 1, so the sign has its place.
        let number = bits.bits(stored)?;
        let first = 1 << (stored - 1);
        let size = ((number | first) << (size - stored)) as i32;
        Ok(if number & first != 0 { -size } else { size })
    }

    /// The older codes of the high mode. 128 numbers share how many bits are stored directly.
    fn read_blocks(&mut self, bits: &mut BitReader, channel: usize) -> Result<i32> {
        let channel = &mut self.channels[channel];
        if channel.block_place == 0 {
            let expected = (channel.size + 128) >> 8;
            let ones = read_ones(bits, 72)? as i32;
            channel.block_size = if ones % 3 == 1 {
                expected - ones / 3 - 1
            } else {
                expected + ones - (ones + 1) / 3
            };
            channel.size += (channel.block_size << 3) - ((channel.size + 16) >> 5);
        }
        channel.block_place = (channel.block_place + 1) % 128;
        let size = u32::try_from(channel.block_size).ok().filter(|&size| size < 32);
        let size = size.ok_or(DAMAGED)?;
        let low = bits.bits(size)?;
        let high = read_ones(bits, 32)?;
        read_sign(bits, low.wrapping_add(high.wrapping_mul(1 << size)))
    }

    /// The newer codes of the high mode, without a loss. They know how large the last numbers were.
    fn read_new(&mut self, bits: &mut BitReader, channel: usize, has_runs: bool) -> Result<i32> {
        if has_runs {
            if self.zeros > 0 {
                self.zeros -= 1;
                if self.zeros > 0 {
                    return Ok(0);
                }
            } else if self.channels.iter().all(|channel| channel.means[0] < 32) {
                self.zeros = read_long(bits)?;
                if self.zeros > 0 {
                    return Ok(0);
                }
            }
        }
        let means = &mut self.channels[channel].means;
        let ones = read_ones(bits, 25)?;
        // Each part starts where the one before ends.
        let size = |i: usize| {
            let mean = means[i];
            let sum = mean.wrapping_add(if i == 2 { 0 } else { mean >> (3 + i) });
            let size = size_of(sum.wrapping_add(64 >> i) >> (7 - i));
            if size < 32 {
                Ok(size)
            } else {
                Err(DAMAGED)
            }
        };
        let mut number = match ones {
            0 | 1 => bits.bits(size(ones as usize)?)?,
            24 => bits.bits(24)?,
            _ => {
                let size = size(2)?;
                bits.bits(size)?.wrapping_add((ones - 2).wrapping_mul(1 << size))
            }
        };
        let starts = [0, 1 << size(0)?, if ones > 1 { 1 << size(1)? } else { 0 }];
        for i in (0..=(ones as usize).min(2)).rev() {
            learn(&mut means[i], 6 - i as u32, number);
            number = number.wrapping_add(starts[i]);
        }
        read_sign(bits, number)
    }

    /// Finds how many bits the next numbers with a loss can have. The channels share them.
    fn share_bits(&mut self, header: &Header) {
        let bits = header.bits as i32;
        let [first, second] = &mut self.channels;
        let loudness = |channel: &Channel| to_log(channel.slow_mean);
        let change = |channel: &Channel| to_log(channel.fast_mean) - loudness(channel) + (3 << 8);
        if header.channels == 1 {
            first.share = (first.share + bits - 768 + change(first)).max(0);
            return;
        }
        let more = if header.flags.has(Flags::JOINT) { 257 } else { 1 };
        let balance = (loudness(second) - loudness(first) + more) >> 1;
        first.share += bits / 2 - 768 - balance + change(first);
        second.share += bits / 2 - 768 + balance + change(second);
        // One can take from the other.
        let sum = first.share + second.share;
        if sum < 0 {
            (first.share, second.share) = (0, 0);
        } else if first.share < 0 {
            (first.share, second.share) = (0, sum);
        } else if second.share < 0 {
            (first.share, second.share) = (sum, 0);
        }
    }

    /// Reads a number with a loss, and how far it is from the right one.
    fn read_with_loss(
        &mut self,
        bits: &mut BitReader,
        channel: usize,
        correction: Option<&mut BitReader>,
    ) -> Result<(i32, i32)> {
        let channel = &mut self.channels[channel];
        // The range from the lowest to the highest number that is possible gets smaller with each bit.
        let range = channel.fast_mean.wrapping_add(48) / 96;
        let mut ones = read_ones(bits, 25)?;
        if ones == 24 {
            ones = read_long(bits)?.wrapping_add(24);
        }
        let count = channel.share >> 8;
        channel.share &= 0xff;
        let (mut low, mut middle, mut high);
        if range == 0 {
            middle = read_sign(bits, ones)?;
            (low, high) = (middle, middle);
        } else {
            middle = (ones.wrapping_mul(2).wrapping_add(1)).wrapping_mul(range) as i32;
            if bits.flag()? {
                middle = middle.wrapping_neg();
            }
            low = middle.wrapping_sub(range as i32);
            high = middle.wrapping_add(range as i32).wrapping_sub(1);
            for _ in 0..count {
                if bits.flag()? {
                    low = middle;
                } else {
                    high = middle.wrapping_sub(1);
                }
                middle = high.wrapping_add(low).wrapping_add(1) >> 1;
                if high == low {
                    break;
                }
            }
        }
        learn(&mut channel.fast_mean, 5, middle.unsigned_abs());
        learn(&mut channel.slow_mean, 8, middle.unsigned_abs());

        let correction = match correction {
            Some(bits) if high != low => {
                // Some numbers need one bit less.
                let most = high.wrapping_sub(low) as u32;
                let size = size_of(most);
                let short = (1u32 << (size % 32)).wrapping_sub(most).wrapping_sub(1);
                let mut number = bits.bits(size - 1)?;
                if number >= short {
                    number = (number << 1).wrapping_sub(short).wrapping_add(bits.bits(1)?);
                }
                let right = if middle < 0 {
                    high.wrapping_sub(number as i32)
                } else {
                    low.wrapping_add(number as i32)
                };
                right.wrapping_sub(middle)
            }
            _ => 0,
        };
        Ok((middle, correction))
    }
}
