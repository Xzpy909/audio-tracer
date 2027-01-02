//! The lines of the spectrum of a channel ("audio spectral frontend"), and how channels are mixed.

use super::tables::{self, Code};
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};
use std::sync::LazyLock;

/// The codes for lines, scale and noise.
static SPECTRUM: LazyLock<[Codes<u16>; 11]> =
    LazyLock::new(|| tables::SPECTRUM.map(|codes| make_codes(codes, 0)));
static SCALE: LazyLock<Codes<i16>> = LazyLock::new(|| make_codes(tables::SCALE, 60));
static NOISE: LazyLock<Codes<u8>> = LazyLock::new(|| make_codes(tables::NOISE, 0));

/// Makes codes from a table. `middle` is the place of the value 0.
pub fn make_codes<T: Copy + Default + TryFrom<i32>>(codes: &[Code], middle: i32) -> Codes<T> {
    Codes::new(codes.iter().map(|&(length, value)| {
        (length.into(), T::try_from(i32::from(value) - middle).unwrap_or_default())
    }))
}

/// The edges of the bands of a block, up to its end.
fn edges(length: usize) -> impl Iterator<Item = usize> + Clone {
    let table: &[u16] = match length {
        1025.. => &tables::BANDS_2048,
        513.. => &tables::BANDS_1024,
        257.. => &tables::BANDS_512,
        129.. => &tables::BANDS_256,
        _ => &tables::BANDS_128,
    };
    let below = table.iter().map(|&edge| edge.into()).take_while(move |&edge| edge < length);
    below.chain([length])
}

/// Blocks with the same scale.
#[derive(Clone, Debug)]
pub struct Group {
    /// The lines of a block.
    pub length: usize,
    /// Where the first block starts in the lines of a frame.
    start: usize,
    count: usize,
    /// The lengths of groups of bands have 3 and not 5 bits.
    is_short: bool,
    /// Which of the two limits for the bands is right.
    half: usize,
    /// The bands that are in the packet.
    bands: usize,
}

/// How a frame is split up.
#[derive(Clone, Debug)]
pub struct Framing {
    pub groups: Vec<Group>,
    /// The number of bands of the second channel, if it has its own.
    side: Option<[usize; 2]>,
}

impl Group {
    fn edges(&self) -> Vec<usize> {
        edges(self.length).collect()
    }
}

/// How many bits the number of bands has: for most channels, and for some that are mixed in ("side").
fn band_bits(length: usize) -> u32 {
    match length {
        384.. => 6,
        192.. => 5,
        _ => 4,
    }
}

pub fn side_bits(length: usize) -> u32 {
    match length {
        480.. => 5,
        240.. => 4,
        _ => 3,
    }
}

impl Framing {
    /// The one of the channel for low frequencies.
    pub fn read_low(frame: usize, bits: &mut BitReader) -> Result<Self> {
        let bands = bits.size(if frame >= 1536 { 3 } else { 2 })?;
        let group =
            Group { length: frame, start: 0, count: 1, is_short: frame <= 512, half: 0, bands };
        Ok(Framing { groups: vec![group], side: None })
    }

    /// `is_dual` means that there is a second number of bands, and `is_side` that there are few.
    pub fn read(frame: usize, is_dual: bool, is_side: bool, bits: &mut BitReader) -> Result<Self> {
        // The kinds of blocks for both halves. 0 is the shortest.
        let (kinds, lengths, is_whole);
        if frame >= 1536 {
            is_whole = bits.flag()?;
            kinds = if is_whole { [4, 4] } else { [bits.size(2)?, bits.size(2)?] };
            lengths = kinds.map(|kind| frame >> (4 - kind));
        } else {
            let kind = bits.size(2)?;
            let length = (if frame > 512 { frame >> 3 } else { frame >> 2 }) << kind;
            if length > frame {
                return Err(DecodeError::Invalid("an AC-4 block is too long"));
            }
            (kinds, lengths, is_whole) = ([kind; 2], [length; 2], length == frame);
        }
        let differ = lengths[0] != lengths[1];
        let (mut bands, mut side) = ([0; 2], [0; 2]);
        for half in 0..if differ { 2 } else { 1 } {
            let length = lengths[half];
            bands[half] = bits.size(if is_side { side_bits(length) } else { band_bits(length) })?;
            if is_dual {
                side[half] = bits.size(band_bits(length))?;
            }
        }
        if !differ {
            (bands[1], side[1]) = (bands[0], side[0]);
        }
        // The blocks of each half, and where a new group starts
        let counts = match is_whole {
            true => [1, 0],
            false => lengths.map(|length| frame / 2 / length),
        };
        let mut groups: Vec<Group> = Vec::new();
        let mut start = 0;
        for block in 0..counts[0] + counts[1] {
            let half = usize::from(block >= counts[0]);
            let length = lengths[half];
            let is_edge = block == 0 || differ && block == counts[0];
            if !is_edge && bits.flag()? {
                if let Some(group) = groups.last_mut() {
                    group.count += 1;
                }
            } else {
                let (is_short, bands) = (kinds[half] <= 2, bands[half]);
                groups.push(Group { length, start, count: 1, is_short, half, bands });
            }
            start += length;
        }
        Ok(Framing { groups, side: is_dual.then_some(side) })
    }

    /// The framing for the second channel of a pair.
    pub fn second(&self) -> Self {
        let mut second = self.clone();
        if let Some(side) = self.side {
            second.groups.iter_mut().for_each(|group| group.bands = side[group.half]);
            second.side = None;
        }
        second
    }

    fn longest(&self) -> usize {
        self.groups.iter().map(|group| group.length).max().unwrap_or(0)
    }

    /// The framing for channels that share one number of bands. It counts for the longest block here.
    pub fn with_share(mut self, longest: usize, count: usize) -> Self {
        let top = edges(longest).nth(count).unwrap_or(longest);
        for group in &mut self.groups {
            let ratio = longest / group.length;
            group.bands = edges(group.length).position(|edge| edge * ratio >= top).unwrap_or(0);
        }
        self
    }

    /// The lengths of the blocks.
    pub fn blocks(&self) -> impl Iterator<Item = usize> + '_ {
        self.groups.iter().flat_map(|group| (0..group.count).map(|_| group.length))
    }
}

/// The longest block of some framings.
pub fn longest(framings: &[&Framing]) -> usize {
    framings.iter().map(|framing| framing.longest()).max().unwrap_or(0)
}

/// Makes the numbers for noise.
#[derive(Clone, Debug)]
pub struct Random {
    a: u8,
    b: u8,
    second: u8,
    first: u8,
}

impl Random {
    /// The state for the noise of a packet.
    pub fn new(sequence: u32) -> Self {
        // 255 numbers are used for each packet.
        let b = sequence % 256;
        let second = 1 + b + 255 * b * (255 + b) / 2;
        Random { a: 0, b: b as u8, second: second as u8, first: (b * 32386) as u8 }
    }

    /// Steps on, and gives the places in the tables.
    pub fn step(&mut self) -> (u8, u8) {
        let places = (self.first, self.second);
        self.a = self.a.wrapping_add(1);
        self.second = self.second.wrapping_add(1);
        if self.a == 255 {
            self.first = self.first.wrapping_add(1);
            self.b = self.b.wrapping_add(1);
            self.a = 0;
        }
        self.first = self.first.wrapping_add(self.a);
        self.second = self.second.wrapping_add(self.b).wrapping_add(self.a);
        places
    }

    pub fn next(&mut self) -> f32 {
        let (first, second) = self.step();
        tables::RANDOM[usize::from(first)] + tables::RANDOM[usize::from(second)]
    }
}

/// Reads two or four lines.
fn read_lines(kind: usize, lines: &mut [i32], bits: &mut BitReader) -> Result<()> {
    let code = i32::from(SPECTRUM[kind - 1].read(bits)?);
    let (base, middle) = match kind {
        1 | 2 => (3, 1),
        3 | 4 => (3, 0),
        5 | 6 => (9, 4),
        7 | 8 => (8, 0),
        9 | 10 => (13, 0),
        _ => (17, 0),
    };
    let mut rest = code;
    for line in lines.iter_mut().rev() {
        *line = rest % base - middle;
        rest /= base;
    }
    if middle == 0 {
        let mut signs = [false; 4];
        for (line, sign) in lines.iter().zip(&mut signs) {
            *sign = *line != 0 && bits.flag()?;
        }
        for (line, sign) in lines.iter_mut().zip(signs) {
            if kind == 11 && *line == 16 {
                let mut size = 4;
                while bits.flag()? {
                    size += 1;
                    if size > 12 {
                        return Err(DecodeError::Invalid("a line of an AC-4 packet is too large"));
                    }
                }
                *line = (1 << size) + bits.bits(size)? as i32;
            }
            if sign {
                *line = -*line;
            }
        }
    }
    Ok(())
}

/// Reads the lines of a channel. They are in the order of the blocks.
pub fn read(
    framing: &Framing,
    frame: usize,
    sequence: u32,
    bits: &mut BitReader,
) -> Result<Vec<f32>> {
    // The kind of codes for each band of each group
    let mut kinds = Vec::with_capacity(framing.groups.len());
    for group in &framing.groups {
        let count = if group.is_short { 3 } else { 5 };
        let mut of_group = Vec::with_capacity(64);
        while of_group.len() < group.bands {
            let kind = bits.size(4)?;
            if kind > 11 {
                return Err(DecodeError::Invalid("an AC-4 packet has codes that do not exist"));
            }
            let mut length = 1;
            loop {
                let more = bits.size(count)?;
                length += more;
                if more < (1 << count) - 1 {
                    break;
                }
            }
            if of_group.len() + length > 128 {
                return Err(DecodeError::Invalid("an AC-4 packet has too many bands"));
            }
            of_group.resize(of_group.len() + length, kind);
        }
        // What is above is only for higher sample rates.
        of_group.truncate(edges(group.length).count() - 1);
        kinds.push(of_group);
    }
    // For each band in the order of the packet: its lines and the largest one
    let mut values = vec![0; frame];
    let mut bands = Vec::new();
    let mut position = 0;
    for (group, kinds) in framing.groups.iter().zip(&kinds) {
        let edges = group.edges();
        for (sfb, &kind) in kinds.iter().enumerate() {
            let size = (edges[sfb + 1] - edges[sfb]) * group.count;
            let lines = &mut values[position..position + size];
            if kind != 0 {
                for lines in lines.chunks_mut(if kind <= 4 { 4 } else { 2 }) {
                    read_lines(kind, lines, bits)?;
                }
            }
            let is_empty = lines.iter().all(|&line| line == 0);
            bands.push((position..position + size, is_empty));
            position += size;
        }
    }
    let mut scale = bits.bits(8)? as i32;
    let mut is_first = true;
    let mut lines = vec![0.0; frame];
    for (range, _) in bands.iter().filter(|(_, is_empty)| !is_empty) {
        if !is_first {
            scale += i32::from(SCALE.read(bits)?);
        }
        is_first = false;
        if !(0..256).contains(&scale) {
            return Err(DecodeError::Invalid("the scale of an AC-4 packet is too large"));
        }
        let gain = (0.25 * (scale - 100) as f32).exp2();
        for (line, &value) in lines[range.clone()].iter_mut().zip(&values[range.clone()]) {
            let size = value.abs() as f32;
            *line = (size * size.cbrt() * gain).copysign(value as f32);
            if line.abs() > 1e9 {
                return Err(DecodeError::Invalid("the sound of an AC-4 packet is too loud"));
            }
        }
    }
    if bits.flag()? {
        let level =
            |lines: &[f32]| (lines.iter().map(|x| x * x).sum::<f32>() / lines.len() as f32).log2();
        let first = bands.iter().find(|(_, is_empty)| !is_empty);
        let mut last = first.map_or(-1000.0, |(range, _)| level(&lines[range.clone()]));
        let mut random = Random::new(sequence);
        for (range, is_empty) in &bands {
            let lines = &mut lines[range.clone()];
            if !is_empty {
                last = level(lines);
                continue;
            }
            let step = NOISE.read(bits)?;
            if step > 0 {
                last = (last + f32::from(step) - 17.0).min(60.0);
                let gain = (0.5 * last).exp2();
                lines.iter_mut().for_each(|line| *line = random.next() * gain);
            }
        }
    }
    // Inside a group, each band has all blocks after each other.
    let mut ordered = vec![0.0; frame];
    let mut position = 0;
    for (group, kinds) in framing.groups.iter().zip(&kinds) {
        let edges = group.edges();
        for band in edges.windows(2).take(kinds.len()) {
            for block in 0..group.count {
                let to = group.start + block * group.length + band[0];
                let size = band[1] - band[0];
                ordered[to..to + size].copy_from_slice(&lines[position..position + size]);
                position += size;
            }
        }
    }
    Ok(ordered)
}

/// How two channels are made from two others: `a`, `b`, `c` and `d` for each band of each group.
#[derive(Clone, Debug)]
pub struct Mix {
    /// Each band has its own gain.
    is_full: bool,
    groups: Vec<MixGroup>,
}

#[derive(Clone, Debug)]
struct MixGroup {
    /// The first line and the lines of a block, and the blocks.
    start: usize,
    length: usize,
    count: usize,
    factors: Vec<[f32; 4]>,
}

const KEEP: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const MIDDLE_SIDE: [f32; 4] = [1.0, 1.0, 1.0, -1.0];

impl Mix {
    pub fn read(framing: &Framing, bits: &mut BitReader) -> Result<Self> {
        let mode = bits.bits(2)?;
        let mut groups = Vec::with_capacity(framing.groups.len());
        for group in &framing.groups {
            let bands = group.bands;
            let factors = match mode {
                0 => Vec::new(),
                1 => {
                    let read = |_| Ok(if bits.flag()? { MIDDLE_SIDE } else { KEEP });
                    (0..bands).map(read).collect::<Result<_>>()?
                }
                _ => vec![MIDDLE_SIDE; bands],
            };
            let &Group { start, length, count, .. } = group;
            groups.push(MixGroup { start, length, count, factors });
        }
        if mode < 3 {
            return Ok(Mix { is_full: false, groups });
        }
        // Each step is for two bands.
        let mut used = Vec::with_capacity(groups.len());
        let all = bits.flag()?;
        for group in &framing.groups {
            let read = |_| Ok(all || bits.flag()?);
            used.push((0..group.bands.div_ceil(2)).map(read).collect::<Result<Vec<_>>>()?);
        }
        let in_time = groups.len() > 1 && bits.flag()?;
        let mut before = vec![0; used[0].len()];
        for (i, (group, used)) in groups.iter_mut().zip(&used).enumerate() {
            let in_time =
                in_time && i > 0 && framing.groups[i].bands == framing.groups[i - 1].bands;
            let mut gains = vec![0; used.len()];
            for band in 0..used.len() {
                if used[band] {
                    let base = match in_time {
                        true => before[band],
                        false if band > 0 => gains[band - 1],
                        false => 0,
                    };
                    gains[band] = base + i32::from(SCALE.read(bits)?);
                }
            }
            for (sfb, factors) in group.factors.iter_mut().enumerate() {
                *factors = KEEP;
                if used[sfb / 2] {
                    let gain = gains[sfb / 2] as f32 * 0.1;
                    *factors = [1.0 + gain, 1.0, 1.0 - gain, -1.0];
                }
            }
            before = gains;
        }
        Ok(Mix { is_full: true, groups })
    }

    /// Replaces two channels with `a * x + b * y` and `c * x + d * y`.
    pub fn run(&self, x: &mut [f32], y: &mut [f32]) {
        for group in &self.groups {
            let edges: Vec<usize> = edges(group.length).collect();
            for block in 0..group.count {
                let start = group.start + block * group.length;
                for (band, &[a, b, c, d]) in edges.windows(2).zip(&group.factors) {
                    let range = start + band[0]..start + band[1];
                    for (x, y) in x[range.clone()].iter_mut().zip(&mut y[range]) {
                        (*x, *y) = (a * *x + b * *y, c * *x + d * *y);
                    }
                }
            }
        }
    }
}

impl Mix {
    /// Adds a part of one channel to another one. The part is only there in the last mode.
    pub fn add(&self, channels: &mut [Vec<f32>], from: usize, to: usize) {
        let mut mix = self.clone();
        for factors in mix.groups.iter_mut().flat_map(|group| &mut group.factors) {
            let gain = if self.is_full { factors[0] - 1.0 } else { 0.0 };
            *factors = [1.0, 0.0, gain, 1.0];
        }
        mix_pair(&mix, channels, from, to);
    }
}

/// Mixes two of some channels.
pub fn mix_pair(mix: &Mix, channels: &mut [Vec<f32>], first: usize, second: usize) {
    if first == second {
        return;
    }
    let [x, y] = channels.get_disjoint_mut([first, second]).unwrap_or_else(|_| {
        // Only the numbers in the source come here.
        unreachable!("two channels that do not exist")
    });
    mix.run(x, y);
}

/// Mixes three channels, which is done in two steps. The number says which channels they have.
pub fn mix_three(kind: usize, mixes: &[Mix], channels: &mut [Vec<f32>]) -> Result<()> {
    // The inputs of both steps. The results take their places.
    const STEPS: [([usize; 2], [usize; 2]); 12] = [
        ([0, 1], [0, 2]),
        ([1, 0], [1, 2]),
        ([0, 2], [0, 1]),
        ([1, 2], [0, 2]),
        ([0, 2], [1, 2]),
        ([2, 1], [0, 1]),
        ([1, 0], [2, 0]),
        ([0, 1], [2, 1]),
        ([2, 0], [1, 0]),
        ([2, 1], [2, 0]),
        ([2, 0], [2, 1]),
        ([1, 2], [1, 0]),
    ];
    let &(first, second) =
        STEPS.get(kind).ok_or(DecodeError::Invalid("an AC-4 packet mixes in a wrong way"))?;
    mix_pair(&mixes[0], channels, first[0], first[1]);
    mix_pair(&mixes[1], channels, second[0], second[1]);
    Ok(())
}
