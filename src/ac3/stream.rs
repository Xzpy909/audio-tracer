//! Decodes the frames of a stream with up to six channels.

use super::allocation::{allocate, ChannelSettings, Settings};
use super::extension::{join_bands, Extension, Shape};
use super::header::{Header, Kind, CHANNELS};
use super::mantissas::{read_frame, Groups};
use super::tables::{COUPLING_JOINED, EXPONENT_PLANS, FAST_GAIN};
use super::transform::{Overlap, Transform, BLOCK};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// What goes on from one frame to the next.
#[derive(Clone, Debug)]
pub(super) struct Stream {
    transform: Transform,
    overlaps: Vec<Overlap>,
    random: u32,
    /// The data for other programs in the last frame, and where each piece of it starts.
    pub extra: (Vec<u8>, Vec<usize>),
}

/// The number of the coupling channel. It holds lines that several channels share. The others come
/// after it, and the one for low frequencies is last.
const SHARED: usize = 0;

/// What E-AC-3 says at the start of a frame. In AC-3 it is all in the blocks.
#[derive(Default)]
struct FrameSettings {
    has_splits: bool,
    has_dither: bool,
    has_allocation: bool,
    has_fast_gains: bool,
    has_corrections: bool,
    has_padding: bool,
    /// 0 if the offsets are here, 1 if they are in the blocks, and 2 if the blocks have one for
    /// each channel.
    offset_mode: u32,
    offsets: (i32, i32),
    /// For each block: if there are new settings for coupling, and if it is used.
    coupling: [(bool, bool); 6],
    /// For each block and channel: how many lines share an exponent, or 0 for the last ones.
    exponents: [[u8; 7]; 6],
    /// Channels with the lines of all blocks in the first one.
    whole: [bool; 7],
    notches: [Option<u32>; 7],
}

/// The settings of a frame that change with its blocks.
struct State {
    settings: Settings,
    coarse_offset: i32,
    channels: Vec<Channel>,
    coupling: Option<Coupling>,
    /// The parts of coupling that belong to the band before, if there was coupling before.
    joined: Option<[bool; 18]>,
    extension: Option<Extension>,
    /// The same for the bands of the extension.
    extension_joined: Option<[bool; 17]>,
    /// Bands of two channels that have the sum and the difference.
    sums: [bool; 4],
}

#[derive(Clone)]
struct Channel {
    exponents: [u8; BLOCK],
    /// The result of the bit allocation.
    levels: [u8; BLOCK],
    /// Whether the levels have to be computed again.
    changed: bool,
    has_exponents: bool,
    allocation: ChannelSettings,
    fine_offset: i32,
    split: bool,
    dither: bool,
    gain: f32,
    /// How loud each band of the coupling channel is, if this channel uses it.
    coupled: bool,
    shares: Option<Vec<f32>>,
    extended: bool,
    shape: Option<Shape>,
    /// The lines of all blocks, from the first block. Lines that are not stored are `None`.
    whole: Option<Vec<Option<[f32; 6]>>>,
}

struct Coupling {
    start: usize,
    bands: Vec<usize>,
    has_phases: bool,
    /// Bands where the right channel has the other sign.
    phases: Vec<bool>,
}

const DAMAGED: DecodeError = DecodeError::Invalid("a block of an AC-3 frame is damaged");

impl Stream {
    pub fn new() -> Self {
        Stream {
            transform: Transform::new(),
            overlaps: vec![Overlap::new(); 6],
            random: 1,
            extra: (Vec::new(), Vec::new()),
        }
    }

    /// Decodes a frame, from after its header. `compress` is whether to make loud parts more quiet
    /// and the other way around, as the frame says.
    pub fn decode(
        &mut self,
        header: &Header,
        bits: &mut BitReader,
        compress: bool,
    ) -> Result<Vec<Vec<f32>>> {
        let count = CHANNELS[header.mode] + usize::from(header.low_frequency);
        let settings = match header.kind {
            Kind::Ac3 => FrameSettings {
                has_splits: true,
                has_dither: true,
                has_allocation: true,
                has_corrections: true,
                has_padding: true,
                ..FrameSettings::default()
            },
            _ => FrameSettings::read(header, bits)?,
        };
        let mut output = vec![Vec::with_capacity(BLOCK * header.blocks); count];
        self.extra.0.clear();
        self.extra.1.clear();
        let mut state = State::new(count, header.low_frequency);
        for block in 0..header.blocks {
            let mut lines = self.read_block(header, &settings, &mut state, block, bits)?;
            let channels = lines[1..].iter_mut().zip(&state.channels[1..]);
            for (((lines, channel), overlap), output) in
                channels.zip(&mut self.overlaps).zip(&mut output)
            {
                if compress && channel.gain != 1.0 {
                    lines.iter_mut().for_each(|line| *line *= channel.gain);
                }
                self.transform.run(lines, channel.split, overlap);
                output.extend_from_slice(lines);
            }
        }
        Ok(output)
    }

    /// Reads a block and gives the lines of all channels.
    fn read_block(
        &mut self,
        header: &Header,
        frame: &FrameSettings,
        state: &mut State,
        block: usize,
        bits: &mut BitReader,
    ) -> Result<Vec<[f32; BLOCK]>> {
        let is_ac3 = header.kind == Kind::Ac3;
        let main = CHANNELS[header.mode];
        let last = state.channels.len() - 1;

        for channel in &mut state.channels[1..=main] {
            channel.split = frame.has_splits && bits.flag()?;
        }
        for channel in &mut state.channels[1..=main] {
            channel.dither = !frame.has_dither || bits.flag()?;
        }
        for program in 0..if header.mode == 0 { 2 } else { 1 } {
            if bits.flag()? {
                let exponent = bits.signed(3)?;
                let gain = (32 + bits.bits(5)?) as f32 * 2f32.powi(exponent - 5);
                // Two programs have one channel each.
                let end = if header.mode == 0 && program == 0 { 2 } else { state.channels.len() };
                state.channels[1 + program..end].iter_mut().for_each(|c| c.gain = gain);
            }
        }

        if !is_ac3 {
            state.read_extension(header, block, bits)?;
        }
        let (is_new, is_used) = match is_ac3 {
            true if bits.flag()? => (true, bits.flag()?),
            true if block == 0 => return Err(DAMAGED),
            true => (false, state.coupling.is_some()),
            false => frame.coupling[block],
        };
        if is_new {
            state.read_coupling(header, is_used, bits)?;
        }
        if state.coupling.is_some() {
            state.read_shares(header, bits)?;
        }
        if header.mode == 2 {
            let start = match (&state.coupling, &state.extension) {
                (Some(coupling), _) => coupling.start,
                (None, Some(extension)) if extension.start <= 61 => 61,
                _ => BLOCK,
            };
            let count = match start {
                37 => 2,
                38..=61 => 3,
                _ => 4,
            };
            if (!is_ac3 && block == 0) || bits.flag()? {
                for sum in &mut state.sums[..count] {
                    *sum = bits.flag()?;
                }
            } else if block == 0 {
                // The sound in old RealAudio files leaves this out
                state.sums.fill(false);
            }
            state.sums[count..].fill(false);
        }

        // Exponents
        let first = if state.coupling.is_some() { SHARED } else { 1 };
        let mut plan = frame.exponents[block];
        if is_ac3 {
            for (i, plan) in plan.iter_mut().enumerate().take(last + 1).skip(first) {
                let size = if i > main { 1 } else { 2 };
                *plan = bits.bits(size)? as u8;
            }
        }
        for (channel, &plan) in state.channels[1..=main].iter_mut().zip(&plan[1..]) {
            let end = match (&state.coupling, &state.extension) {
                (Some(coupling), _) if channel.coupled => coupling.start,
                (_, Some(extension)) if channel.extended => extension.start,
                _ if plan == 0 => continue,
                _ => {
                    let code = bits.size(6)?;
                    if code > 60 {
                        return Err(DAMAGED);
                    }
                    73 + 3 * code
                }
            };
            channel.changed |= channel.allocation.end != end;
            channel.allocation.end = end;
        }
        for (i, channel) in state.channels.iter_mut().enumerate().skip(first) {
            if plan[i] > 0 {
                channel.read_exponents(bits, 1 << (plan[i] - 1), i == SHARED)?;
                if (1..=main).contains(&i) {
                    // How far the values are from the limit, for decoders with whole numbers
                    bits.skip(2)?;
                }
            } else if !channel.has_exponents {
                return Err(DAMAGED);
            }
        }

        state.read_allocation(header, frame, block, first, bits)?;
        if frame.has_padding && bits.flag()? {
            let size = bits.size(9)?;
            let mut content = bits.clone();
            bits.skip(8 * size)?;
            self.extra.1.push(self.extra.0.len());
            for _ in 0..size {
                self.extra.0.push(content.bits(8)? as u8);
            }
        }

        // An offset of 0 for all channels means that nothing is stored.
        let is_empty = state.coarse_offset == 0
            && state.channels[first..].iter().all(|channel| channel.fine_offset == 0);
        for channel in &mut state.channels[first..] {
            if is_empty {
                channel.levels = [0; BLOCK];
                channel.changed = true;
            } else if std::mem::take(&mut channel.changed) {
                let offset = ((state.coarse_offset - 15) * 16 + channel.fine_offset) * 4;
                channel.allocation.offset = offset;
                let Channel { allocation, exponents, levels, .. } = channel;
                let rate = (header.rate_index, header.halvings);
                allocate(&state.settings, allocation, rate, exponents, levels);
            }
        }

        // The lines. The coupling channel comes after the first channel that uses it.
        let mut lines = vec![[0.0; BLOCK]; last + 1];
        let mut groups = Groups::default();
        let mut has_shared = false;
        for i in 1..=last {
            state.channels[i].read_lines(
                bits,
                &mut groups,
                frame.whole[i],
                block,
                &mut lines[i],
            )?;
            if state.channels[i].coupled && !std::mem::replace(&mut has_shared, true) {
                let whole = frame.whole[SHARED];
                state.channels[SHARED].read_lines(
                    bits,
                    &mut groups,
                    whole,
                    block,
                    &mut lines[SHARED],
                )?;
            }
        }
        self.finish_lines(state, frame, main, &mut lines);
        Ok(lines)
    }

    /// Adds what is not stored for each channel by itself. Lines that are not stored at all are
    /// NaN before, and get noise.
    fn finish_lines(
        &mut self,
        state: &State,
        frame: &FrameSettings,
        main: usize,
        lines: &mut [[f32; BLOCK]],
    ) {
        let random = &mut self.random;
        let mut noise = || {
            *random ^= *random << 13;
            *random ^= *random >> 17;
            *random ^= *random << 5;
            *random as i32 as f32 / (1u32 << 31) as f32
        };
        let (shared, others) = lines.split_first_mut().expect("there is always one");
        let channels = &state.channels;
        for (i, (channel, lines)) in channels[1..].iter().zip(others.iter_mut()).enumerate() {
            if let (Some(coupling), Some(shares)) = (&state.coupling, &channel.shares) {
                let mut start = coupling.start;
                for ((&size, &share), &phase) in
                    coupling.bands.iter().zip(shares).zip(&coupling.phases)
                {
                    let share = if phase && i == 1 { -share } else { share };
                    for i in start..start + size {
                        lines[i] = shared[i] * share;
                        if shared[i].is_nan() {
                            let level = scale(channels[SHARED].exponents[i]) * share;
                            let dither = if channel.dither { NOISE * noise() } else { 0.0 };
                            lines[i] = level * dither;
                        }
                    }
                    start += size;
                }
            }
            let end = channel.allocation.end;
            for (line, &exponent) in lines[..end].iter_mut().zip(&channel.exponents) {
                if line.is_nan() {
                    let dither = if channel.dither { NOISE * noise() } else { 0.0 };
                    *line = dither * scale(exponent);
                }
            }
        }
        if main == 2 && state.sums.contains(&true) {
            let end = channels[1].allocation.end.min(channels[2].allocation.end);
            let (left, right) = others.split_at_mut(1);
            for (i, band) in [13, 25, 37, 61, 253].windows(2).enumerate() {
                if state.sums[i] {
                    let band = band[0].min(end)..band[1].min(end);
                    for (a, b) in left[0][band.clone()].iter_mut().zip(&mut right[0][band]) {
                        (*a, *b) = (*a + *b, *a - *b);
                    }
                }
            }
        }
        if let Some(extension) = &state.extension {
            for (i, channel) in channels.iter().enumerate().skip(1) {
                if let Some(shape) = &channel.shape {
                    extension.run(&mut others[i - 1], shape, frame.notches[i], &mut noise);
                }
            }
        }
    }
}

/// How loud the noise is for lines that are not stored.
const NOISE: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The factor for an exponent, which is at most 24.
#[inline]
fn scale(exponent: u8) -> f32 {
    f32::from_bits((127 - u32::from(exponent)) << 23)
}

impl FrameSettings {
    fn read(header: &Header, bits: &mut BitReader) -> Result<Self> {
        let main = CHANNELS[header.mode];
        let last = main + usize::from(header.low_frequency);
        let blocks = header.blocks;
        let mut frame = FrameSettings::default();
        let has_plans = blocks == 6 && !bits.flag()?;
        let has_whole = blocks == 6 && bits.flag()?;
        frame.offset_mode = bits.bits(2)?;
        let has_transients = bits.flag()?;
        frame.has_splits = bits.flag()?;
        frame.has_dither = bits.flag()?;
        frame.has_allocation = bits.flag()?;
        frame.has_fast_gains = bits.flag()?;
        frame.has_corrections = bits.flag()?;
        frame.has_padding = bits.flag()?;
        let has_notches = bits.flag()?;
        if header.mode > 1 {
            let mut is_used = false;
            for (block, coupling) in frame.coupling[..blocks].iter_mut().enumerate() {
                let is_new = block == 0 || bits.flag()?;
                if is_new {
                    is_used = bits.flag()?;
                }
                *coupling = (is_new, is_used);
            }
        }
        let coupled = frame.coupling.iter().filter(|coupling| coupling.1).count();
        if has_plans {
            for i in if coupled > 0 { 0 } else { 1 }..=main {
                let plan = EXPONENT_PLANS[bits.size(5)?];
                for (exponents, size) in frame.exponents.iter_mut().zip(plan) {
                    exponents[i] = size;
                }
            }
        } else {
            for (exponents, coupling) in frame.exponents[..blocks].iter_mut().zip(&frame.coupling) {
                for size in &mut exponents[if coupling.1 { 0 } else { 1 }..=main] {
                    *size = bits.bits(2)? as u8;
                }
            }
        }
        if header.low_frequency {
            for exponents in &mut frame.exponents[..blocks] {
                exponents[last] = bits.bits(1)? as u8;
            }
        }
        // For programs that turn the frame into AC-3
        if header.is_first_kind && (blocks == 6 || bits.flag()?) {
            bits.skip(5 * main)?;
        }
        if has_whole {
            for i in if coupled == 6 { 0 } else { 1 }..=last {
                let is_once = (1..6).all(|block| {
                    frame.exponents[block][i] == 0 && (i > 0 || !frame.coupling[block].0)
                });
                frame.whole[i] = is_once && bits.flag()?;
            }
        }
        if frame.offset_mode == 0 {
            frame.offsets = (bits.bits(6)? as i32, bits.bits(4)? as i32);
        }
        if has_transients {
            // How to hide noise before sudden sounds. This is optional, and not done here.
            for _ in 0..main {
                if bits.flag()? {
                    bits.skip(18)?;
                }
            }
        }
        if has_notches {
            for notch in &mut frame.notches[1..=main] {
                if bits.flag()? {
                    *notch = Some(bits.bits(5)?);
                }
            }
        }
        if blocks > 1 && bits.flag()? {
            // Where the blocks start
            let words = header.size / 2;
            let size = 4 + words.next_power_of_two().trailing_zeros() as usize;
            bits.skip((blocks - 1) * size)?;
        }
        Ok(frame)
    }
}

impl State {
    /// `count` is without the coupling channel.
    fn new(count: usize, low_frequency: bool) -> Self {
        let allocation = ChannelSettings {
            start: 0,
            end: 0,
            fast_gain: FAST_GAIN[4],
            offset: 0,
            leaks: (0, 0),
            is_low_frequency: false,
            corrections: Vec::new(),
        };
        let channel = Channel {
            exponents: [0; BLOCK],
            levels: [0; BLOCK],
            changed: true,
            has_exponents: false,
            allocation,
            fine_offset: 0,
            split: false,
            dither: false,
            gain: 1.0,
            coupled: false,
            shares: None,
            extended: false,
            shape: None,
            whole: None,
        };
        let mut channels = vec![channel; count + 1];
        if low_frequency {
            channels[count].allocation.is_low_frequency = true;
            channels[count].allocation.end = 7;
        }
        State {
            settings: Settings::new(2, 1, 1, 2, 7),
            coarse_offset: 0,
            channels,
            coupling: None,
            joined: None,
            extension: None,
            extension_joined: None,
            sums: [false; 4],
        }
    }

    /// Reads the settings for making high frequencies.
    fn read_extension(
        &mut self,
        header: &Header,
        block: usize,
        bits: &mut BitReader,
    ) -> Result<()> {
        let main = CHANNELS[header.mode];
        if block == 0 || bits.flag()? {
            if bits.flag()? {
                for channel in &mut self.channels[1..=main] {
                    channel.extended = header.mode == 1 || bits.flag()?;
                }
                self.extension = Some(Extension::read(bits, &mut self.extension_joined)?);
            } else {
                self.extension = None;
                self.channels.iter_mut().for_each(|channel| channel.extended = false);
            }
        }
        if let Some(extension) = &self.extension {
            for channel in &mut self.channels[1..=main] {
                if channel.extended && (channel.shape.is_none() || bits.flag()?) {
                    channel.shape = Some(extension.read_shape(bits)?);
                }
            }
        }
        for channel in self.channels.iter_mut().filter(|channel| !channel.extended) {
            channel.shape = None;
        }
        Ok(())
    }

    /// Reads which lines are in the coupling channel, and which channels use it.
    fn read_coupling(
        &mut self,
        header: &Header,
        is_used: bool,
        bits: &mut BitReader,
    ) -> Result<()> {
        let main = CHANNELS[header.mode];
        self.channels[SHARED].changed = true;
        if !is_used {
            self.coupling = None;
            for channel in &mut self.channels[1..=main] {
                (channel.coupled, channel.shares) = (false, None);
            }
            self.channels[SHARED].allocation.leaks = (0, 0);
            return Ok(());
        }
        let is_ac3 = header.kind == Kind::Ac3;
        if is_ac3 && header.mode < 2 {
            return Err(DAMAGED);
        }
        if !is_ac3 && bits.flag()? {
            return Err(DecodeError::Unsupported("enhanced coupling in E-AC-3"));
        }
        for channel in &mut self.channels[1..=main] {
            channel.coupled = (!is_ac3 && header.mode == 2) || bits.flag()?;
            if !channel.coupled {
                channel.shares = None;
            }
        }
        let has_phases = header.mode == 2 && bits.flag()?;
        let start = bits.size(4)?;
        let end = match &self.extension {
            Some(extension) => (extension.start - 37) / 12,
            None => bits.size(4)? + 3,
        };
        if start >= end {
            return Err(DAMAGED);
        }
        // Parts that are not sent stay as they were.
        let mut joined = self.joined.unwrap_or(COUPLING_JOINED);
        if is_ac3 || bits.flag()? {
            for joined in &mut joined[start + 1..end] {
                *joined = bits.flag()?;
            }
        }
        self.joined = Some(joined);
        let bands = join_bands(&joined[start..end]);
        let (start, end) = (37 + 12 * start, 37 + 12 * end);
        let phases = vec![false; bands.len()];
        self.coupling = Some(Coupling { start, bands, has_phases, phases });
        (self.channels[SHARED].allocation.start, self.channels[SHARED].allocation.end) =
            (start, end);
        Ok(())
    }

    /// Reads how loud the channels are in each band of the coupling channel.
    fn read_shares(&mut self, header: &Header, bits: &mut BitReader) -> Result<()> {
        let coupling = self.coupling.as_mut().expect("coupling is used");
        let is_ac3 = header.kind == Kind::Ac3;
        let mut is_new = false;
        for channel in self.channels.iter_mut().filter(|channel| channel.coupled) {
            let is_implied = !is_ac3 && channel.shares.is_none();
            if is_implied || bits.flag()? {
                is_new = true;
                let shift = 3 * bits.bits(2)?;
                let mut shares = Vec::with_capacity(coupling.bands.len());
                for _ in 0..coupling.bands.len() {
                    let exponent = bits.bits(4)?;
                    let mantissa = bits.bits(4)? as f32;
                    let share =
                        if exponent == 15 { mantissa / 16.0 } else { (mantissa + 16.0) / 32.0 };
                    shares.push(8.0 * share * 0.5f32.powi((exponent + shift) as i32));
                }
                channel.shares = Some(shares);
            } else if channel.shares.as_ref().is_none_or(|s| s.len() != coupling.bands.len()) {
                return Err(DAMAGED);
            }
        }
        if coupling.has_phases && is_new {
            for phase in &mut coupling.phases {
                *phase = bits.flag()?;
            }
        }
        Ok(())
    }

    /// Reads the settings for the bit allocation.
    fn read_allocation(
        &mut self,
        header: &Header,
        frame: &FrameSettings,
        block: usize,
        first: usize,
        bits: &mut BitReader,
    ) -> Result<()> {
        let is_ac3 = header.kind == Kind::Ac3;
        let mut changed = false;
        if frame.has_allocation {
            if bits.flag()? {
                let mut next = |size| bits.size(size);
                self.settings = Settings::new(next(2)?, next(2)?, next(2)?, next(2)?, next(3)?);
                changed = true;
            } else if is_ac3 && block == 0 {
                return Err(DAMAGED);
            }
        }
        if is_ac3 {
            if bits.flag()? {
                self.coarse_offset = bits.bits(6)? as i32;
                for channel in &mut self.channels[first..] {
                    channel.fine_offset = bits.bits(4)? as i32;
                    channel.allocation.fast_gain = FAST_GAIN[bits.size(3)?];
                }
                changed = true;
            } else if block == 0 {
                return Err(DAMAGED);
            }
        } else {
            if frame.offset_mode == 0 {
                self.coarse_offset = frame.offsets.0;
                self.channels.iter_mut().for_each(|c| c.fine_offset = frame.offsets.1);
            } else if block == 0 || bits.flag()? {
                self.coarse_offset = bits.bits(6)? as i32;
                if frame.offset_mode == 1 {
                    let offset = bits.bits(4)? as i32;
                    self.channels.iter_mut().for_each(|channel| channel.fine_offset = offset);
                } else {
                    for channel in &mut self.channels[first..] {
                        channel.fine_offset = bits.bits(4)? as i32;
                    }
                }
                changed = true;
            }
            let has_gains = frame.has_fast_gains && bits.flag()?;
            for channel in &mut self.channels[first..] {
                let gain = FAST_GAIN[if has_gains { bits.size(3)? } else { 4 }];
                channel.changed |= gain != channel.allocation.fast_gain;
                channel.allocation.fast_gain = gain;
            }
            if header.is_first_kind && bits.flag()? {
                bits.skip(10)?;
            }
        }
        if first == SHARED {
            // The lowest possible value is 768, so 0 means that there was none in this frame.
            let shared = &mut self.channels[SHARED].allocation;
            let is_first = shared.leaks.0 == 0;
            if (!is_ac3 && is_first) || bits.flag()? {
                let mut leak = || Ok((bits.bits(3)? as i32 * 256) + 768);
                shared.leaks = (leak()?, leak()?);
                changed = true;
            } else if is_first {
                return Err(DAMAGED);
            }
        }
        if frame.has_corrections && bits.flag()? {
            let main = CHANNELS[header.mode];
            let kinds: Vec<u32> = (first..=main).map(|_| bits.bits(2)).collect::<Result<_>>()?;
            for (channel, kind) in self.channels[first..=main].iter_mut().zip(kinds) {
                match kind {
                    0 => {}
                    1 => {
                        let count = bits.size(3)? + 1;
                        let mut read = || {
                            let (skip, size) = (bits.bits(5)? as u8, bits.bits(4)? as u8);
                            let change = bits.bits(3)? as i32;
                            Ok((skip, size, (change - if change < 4 { 4 } else { 3 }) * 128))
                        };
                        channel.allocation.corrections =
                            (0..count).map(|_| read()).collect::<Result<_>>()?;
                    }
                    2 => channel.allocation.corrections.clear(),
                    _ => return Err(DAMAGED),
                }
            }
            changed = true;
        }
        if changed {
            self.channels.iter_mut().for_each(|channel| channel.changed = true);
        }
        Ok(())
    }
}

impl Channel {
    /// Reads new exponents. They are stored as the difference to the one before, with three in one
    /// number. `share` is how many lines have the same one.
    fn read_exponents(
        &mut self,
        bits: &mut BitReader,
        share: usize,
        is_shared: bool,
    ) -> Result<()> {
        let (start, end) = (self.allocation.start, self.allocation.end);
        let mut last = bits.bits(4)? as i32;
        let (mut line, groups);
        if is_shared {
            // The first number is only the base for the others.
            last *= 2;
            (line, groups) = (start, (end - start) / (3 * share));
        } else {
            self.exponents[0] = last as u8;
            (line, groups) = (1, (end - 1 + 3 * (share - 1)) / (3 * share));
        }
        for _ in 0..groups {
            let code = bits.bits(7)? as i32;
            if code >= 125 {
                return Err(DAMAGED);
            }
            for change in [code / 25, code / 5 % 5, code % 5] {
                last += change - 2;
                if !(0..=24).contains(&last) {
                    return Err(DAMAGED);
                }
                for _ in 0..share {
                    if let Some(exponent) = self.exponents.get_mut(line) {
                        *exponent = last as u8;
                    }
                    line += 1;
                }
            }
        }
        self.changed = true;
        self.has_exponents = true;
        Ok(())
    }

    /// Reads the lines of a block. The ones that are not stored become NaN.
    fn read_lines(
        &mut self,
        bits: &mut BitReader,
        groups: &mut Groups,
        whole: bool,
        block: usize,
        lines: &mut [f32; BLOCK],
    ) -> Result<()> {
        let range = self.allocation.start..self.allocation.end;
        let lines = lines[range.clone()].iter_mut().zip(&self.exponents[range.clone()]);
        let levels = &self.levels[range];
        if whole {
            if block == 0 {
                self.whole = Some(read_frame(bits, levels)?);
            }
            for ((line, &exponent), all) in lines.zip(self.whole.iter().flatten()) {
                *line = all.map_or(f32::NAN, |all| all[block] * scale(exponent));
            }
        } else {
            for ((line, &exponent), &level) in lines.zip(levels) {
                *line = groups.read(bits, level)?.map_or(f32::NAN, |v| v * scale(exponent));
            }
        }
        Ok(())
    }
}
