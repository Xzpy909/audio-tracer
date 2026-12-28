//! Reads the channels of a part of a packet.

use super::header::{DAMAGED, NO_START};
use super::matrix::{run_matrices, Matrix, Noise};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The most channels there can be, with two for noise.
pub(super) const CHANNELS: usize = 16;

/// The most samples of a packet.
const SAMPLES: usize = 160;

/// The samples of a packet. The first index is the time.
pub(super) type Rows = [[i32; CHANNELS]; SAMPLES];

/// What a part of the packets needs from those before.
#[derive(Clone, Debug)]
pub(super) struct Part {
    /// The channels it has.
    first: usize,
    last: usize,
    /// How many channels there are after the matrices, with those of the parts before.
    count: usize,
    /// Where each channel goes.
    order: [usize; CHANNELS],
    noise: Noise,
    /// Whether it has objects. Then its samples can have 32 bits, and matrices are stored in another
    /// way.
    has_objects: bool,
    /// Which settings can change. Each has a bit.
    can_change: u32,
    has_size: bool,
    /// How many samples a block has.
    block: usize,
    matrices: Vec<Matrix>,
    /// How much louder each channel is in the end. It can also be less than 0.
    shifts: [i32; CHANNELS],
    /// How many of the lowest bits of each channel are not used.
    steps: [u32; CHANNELS],
    channels: [Channel; CHANNELS],
}

/// How a channel is stored.
#[derive(Clone, Copy, Debug, Default)]
struct Channel {
    /// The first one predicts from the last samples, the second one from what was wrong with the
    /// last predictions.
    filters: [Filter; 2],
    offset: i32,
    /// The kind of codes, or 0 for none.
    codes: u32,
    /// How many bits a sample has after its code.
    bits: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Filter {
    count: usize,
    shift: u32,
    /// The first one is for the newest value.
    factors: [i32; 8],
    last: [i32; 8],
}

impl Part {
    /// Reads the settings that come where one can start to decode.
    fn read(bits: &mut BitReader) -> Result<Self> {
        let (has_noise_channels, has_objects) = match bits.bits(14)? {
            0x31ea => (true, false),
            0x31eb => (false, false),
            0x31ec => (false, true),
            _ => return Err(DecodeError::Invalid("a part of a TrueHD packet has a wrong start")),
        };
        // The time
        bits.skip(16)?;
        let first = bits.size(4)?;
        let last = bits.size(4)?;
        let count = bits.size(4)? + 1;
        let shift = bits.bits(4)?;
        let seed = bits.bits(23)?;
        // The most bits that some values have
        bits.skip(4 + 5 + 5 + 5)?;
        let has_size = bits.flag()?;
        // A check of the samples before, and how loud to play this
        bits.skip(8 + 16)?;
        // A part without channels of its own can have fewer channels in the end than there were
        // before it.
        let is_empty = first == last + 1;
        if first > last + 1
            || (last >= count && !is_empty)
            || (has_noise_channels && count > CHANNELS - 2)
        {
            return Err(DAMAGED);
        }
        let mut order = [0; CHANNELS];
        let mut found = 0u32;
        for to in &mut order[..count] {
            *to = bits.size(6)?;
            if *to >= count || found >> *to & 1 == 1 {
                return Err(DAMAGED);
            }
            found |= 1 << *to;
        }
        bits.skip(8)?;
        Ok(Part {
            first,
            last,
            count,
            order,
            noise: Noise { seed, shift, has_channels: has_noise_channels },
            has_objects,
            can_change: 0xff,
            has_size,
            block: 8,
            matrices: Vec::new(),
            shifts: [0; CHANNELS],
            steps: [0; CHANNELS],
            channels: [Channel { bits: 24, ..Channel::default() }; CHANNELS],
        })
    }

    /// Reads settings that changed.
    fn update(&mut self, bits: &mut BitReader, samples: usize) -> Result<()> {
        if self.can_change & 1 != 0 && bits.flag()? {
            self.can_change = bits.bits(8)?;
        }
        let can_change = self.can_change;
        let has_new = |bits: &mut BitReader, i: u32| Ok(can_change >> i & 1 == 1 && bits.flag()?);
        if has_new(bits, 7)? {
            self.block = bits.size(9)?;
            if !(8..=samples).contains(&self.block) {
                return Err(DAMAGED);
            }
        }
        if has_new(bits, 6)? {
            if self.has_objects {
                Matrix::update_all(&mut self.matrices, bits, self.count)?;
            } else {
                self.matrices = Matrix::read_all(bits, self.count, self.noise.has_channels)?;
            }
        }
        if has_new(bits, 5)? {
            for shift in &mut self.shifts[..self.count] {
                *shift = bits.signed(4)?;
            }
        }
        if has_new(bits, 4)? {
            for step in &mut self.steps[..=self.last] {
                *step = bits.bits(4)?;
            }
        }
        for channel in &mut self.channels[self.first..=self.last] {
            if !bits.flag()? {
                continue;
            }
            for (i, filter) in channel.filters.iter_mut().enumerate() {
                if has_new(bits, 3 - i as u32)? {
                    filter.read(bits, i == 1)?;
                }
            }
            if has_new(bits, 1)? {
                channel.offset = bits.signed(15)?;
            }
            channel.codes = bits.bits(2)?;
            channel.bits = bits.bits(5)?;
            let [first, second] = &channel.filters;
            if channel.bits > if self.has_objects { 31 } else { 24 }
                || first.count + second.count > 8
                || (first.count > 0 && second.count > 0 && first.shift != second.shift)
            {
                return Err(DAMAGED);
            }
        }
        Ok(())
    }
}

impl Filter {
    fn read(&mut self, bits: &mut BitReader, is_second: bool) -> Result<()> {
        self.count = bits.size(4)?;
        if self.count > if is_second { 4 } else { 8 } {
            return Err(DAMAGED);
        }
        self.factors = [0; 8];
        if self.count == 0 {
            return Ok(());
        }
        self.shift = bits.bits(4)?;
        let size = bits.bits(5)?;
        let shift = bits.bits(3)?;
        if !(1..=16).contains(&size) || size + shift > 16 {
            return Err(DAMAGED);
        }
        for factor in &mut self.factors[..self.count] {
            *factor = bits.signed(size)? << shift;
        }
        // The first filter always goes on with the samples there are.
        if bits.flag()? {
            if !is_second {
                return Err(DAMAGED);
            }
            let size = bits.bits(4)?;
            let shift = bits.bits(4)?;
            self.last = [0; 8];
            for last in &mut self.last[..self.count] {
                *last = if size > 0 { bits.signed(size)? << shift } else { 0 };
            }
        }
        Ok(())
    }
}

/// Reads a part of a packet, and puts its channels into the rows. If it is the last part, the rows
/// are the output afterwards. It gives the number of channels, and how many samples are not silence
/// at the end of the stream.
pub(super) fn read_part(
    data: &[u8],
    state: &mut Option<Part>,
    rows: &mut Rows,
    samples: usize,
    is_last: bool,
) -> Result<(usize, usize)> {
    let mut bits = BitReader::new(data);
    let mut start = 0;
    let mut noise = [0; 256];
    let noise_mask = samples.next_power_of_two() - 1;
    let mut output = [[0; CHANNELS]; SAMPLES];
    loop {
        if bits.flag()? {
            if bits.flag()? {
                *state = Some(Part::read(&mut bits)?);
            }
            state.as_mut().ok_or(NO_START)?.update(&mut bits, samples)?;
        }
        let part = state.as_mut().ok_or(NO_START)?;
        let end = start + part.block;
        if end > samples {
            return Err(DAMAGED);
        }
        if part.has_size {
            bits.skip(16)?;
        }
        let mut low_bits = [0; SAMPLES];
        read_samples(part, &mut bits, &mut rows[start..end], &mut low_bits)?;
        if part.has_size {
            bits.skip(8)?;
        }
        for i in part.first..=part.last {
            part.channels[i].predict(&mut rows[start..end], i, part.steps[i], part.has_objects)?;
        }

        if is_last {
            if part.noise.has_channels {
                part.noise.fill_channels(&mut rows[start..end], part.count);
            } else if start == 0 {
                part.noise.fill(&mut noise[..=noise_mask]);
                rows.iter_mut().for_each(|row| row[part.count..].fill(0));
            }
            let (matrices, steps) = (&part.matrices, &part.steps);
            run_matrices(matrices, rows, start..end, &low_bits, steps, &noise, samples);
            for (row, output) in rows[start..end].iter().zip(&mut output[start..end]) {
                let channels = row.iter().zip(&part.order).zip(&part.shifts).take(part.count);
                for ((&sample, &to), &shift) in channels {
                    // Nothing has more than 24 bits, unless it is damaged or an object.
                    let sample = if shift < 0 { sample >> -shift } else { sample << shift };
                    output[to] = if part.has_objects { sample } else { sample << 8 >> 8 };
                }
            }
        }
        start = end;
        if bits.flag()? {
            break;
        }
    }
    let count = state.as_ref().map_or(0, |part| part.count);
    if start != samples {
        return Err(DAMAGED);
    }
    if is_last {
        *rows = output;
        if let Some(part) = state.as_mut().filter(|part| part.has_objects) {
            part.matrices.iter_mut().try_for_each(Matrix::finish_packet)?;
        }
    }

    // At the end of the stream, some samples can be silence that does not belong to it.
    bits.skip(bits.remaining() % 16)?;
    let mut length = samples;
    if bits.remaining() >= 32 && bits.bits(18)? == 0x348d3 && bits.flag()? {
        length = samples.saturating_sub(bits.size(13)?);
    }
    Ok((count, length))
}

/// Reads the samples of a block, without what the filters add.
fn read_samples(
    part: &Part,
    bits: &mut BitReader,
    rows: &mut [[i32; CHANNELS]],
    low_bits: &mut [u64; SAMPLES],
) -> Result<()> {
    /// The settings of a channel in a form that is fast to use.
    #[derive(Clone, Copy, Default)]
    struct Code {
        kind: u32,
        bits: u32,
        offset: i64,
        step: u32,
    }
    let mut codes = [Code::default(); CHANNELS];
    let channels = part.first..part.last + 1;
    for i in channels.clone() {
        let channel = &part.channels[i];
        let step = part.steps[i];
        let bits = channel.bits.checked_sub(step).ok_or(DAMAGED)?;
        // The middle of the values
        let middle = match channel.codes {
            0 => 1i64 << bits >> 1,
            kind => 4i64 << bits >> kind,
        };
        codes[i] =
            Code { kind: channel.codes, bits, offset: i64::from(channel.offset) - middle, step };
    }
    for (row, low_bits) in rows.iter_mut().zip(low_bits) {
        for (i, matrix) in part.matrices.iter().enumerate() {
            if matrix.low_bits > 0 {
                *low_bits |= u64::from(bits.bits(matrix.low_bits)?) << (3 * i);
            }
        }
        for (value, code) in row[channels.clone()].iter_mut().zip(&codes[channels.clone()]) {
            let next = bits.ahead();
            let (size, high) = if code.kind > 0 { read_code(next, code.kind) } else { (0, 0) };
            let low = (next << size >> 1 >> (63 - code.bits)) as i64;
            bits.skip((size + code.bits) as usize)?;
            let sum = (i64::from(high) << code.bits) + low + code.offset;
            *value = (sum << code.step) as i32;
        }
    }
    Ok(())
}

/// Gives the size and the value of the code at the start of these bits.
///
/// Values in the middle have short codes: a 1 and 2, 1 or 0 bits. The other codes start with two
/// bits for the direction, and then have a 0 for each step.
#[inline]
fn read_code(bits: u64, kind: u32) -> (u32, i32) {
    let middle_bits = 3 - kind;
    if bits >> 63 == 1 {
        return (1 + middle_bits, (bits << 1 >> 1 >> (63 - middle_bits)) as i32);
    }
    let zeros = (bits << 2).leading_zeros().min(6);
    // The last bit of the longest code has no meaning.
    let size = if zeros == 6 { 9 } else { 3 + zeros };
    let is_high = bits >> 62 == 1;
    (size, if is_high { (1 << middle_bits) + zeros as i32 } else { -1 - zeros as i32 })
}

impl Channel {
    /// Adds what is expected from the samples before.
    fn predict(
        &mut self,
        rows: &mut [[i32; CHANNELS]],
        channel: usize,
        step: u32,
        is_wide: bool,
    ) -> Result<()> {
        let [first, second] = &mut self.filters;
        let shift = if first.count > 0 { first.shift } else { second.shift };
        let mask = -1i64 << step;
        let range = if is_wide { -(1i64 << 31)..1 << 31 } else { -(1 << 23)..1 << 23 };
        for row in rows {
            let sum = first.sum() + if second.count > 0 { second.sum() } else { 0 };
            let expected = sum >> shift;
            let sample = i64::from(row[channel]) + (expected & mask);
            let error = sample - expected;
            if !range.contains(&sample) || !range.contains(&error) {
                return Err(DAMAGED);
            }
            first.push(sample as i32);
            second.push(error as i32);
            row[channel] = sample as i32;
        }
        Ok(())
    }
}

impl Filter {
    #[inline]
    fn sum(&self) -> i64 {
        let products = self.last.iter().zip(&self.factors);
        products.map(|(&last, &factor)| i64::from(last) * i64::from(factor)).sum()
    }

    #[inline]
    fn push(&mut self, value: i32) {
        self.last.copy_within(..7, 1);
        self.last[0] = value;
    }
}
