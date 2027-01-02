//! Makes two channels from one and some parameters ("advanced coupling", A-CPL).

use super::element::Five;
use super::spectrum::make_codes;
use super::tables;
use crate::ac3::filter_bank::{Bands, BANDS};
use crate::bits::BitReader;
use crate::codes::Codes;
use crate::error::{DecodeError, Result};
use std::collections::VecDeque;
use std::sync::LazyLock;

/// For each kind of parameter, for fine and coarse steps: the codes for the first band, for a difference
/// to the band before and to the time before.
static CODES: LazyLock<[[[Codes<i16>; 3]; 2]; 4]> = LazyLock::new(|| {
    let mut kind = 0;
    tables::ACPL.map(|steps| {
        kind += 1;
        steps.map(|[first, band, time]| {
            // Only gamma can start below 0.
            let middle = if kind == 4 { (first.len() as i32 - 1) / 2 } else { 0 };
            let steps = |codes: &[tables::Code]| make_codes(codes, (codes.len() as i32 - 1) / 2);
            [make_codes(first, middle), steps(band), steps(time)]
        })
    })
});

const INVALID: DecodeError = DecodeError::Invalid("the coupling of an AC-4 packet is damaged");

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Alpha,
    Beta,
    Beta3,
    Gamma,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// The number of groups of bands.
    count: usize,
    /// For alpha and beta, and for gamma
    is_coarse: [bool; 2],
    /// Below this band, both channels are in the packet.
    pub start: usize,
}

/// The group of each band, with so many groups.
fn group(count: usize, band: usize) -> usize {
    const ENDS: [usize; 15] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 14, 18, 23, 35, 64];
    const GROUPS: [[u8; 15]; 3] = [
        [0, 1, 2, 3, 4, 4, 5, 5, 6, 6, 7, 8, 9, 10, 11],
        [0, 1, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8],
        [0, 1, 2, 2, 3, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6],
    ];
    let place = ENDS.partition_point(|&end| end <= band).min(14);
    match count {
        12 => GROUPS[0][place].into(),
        9 => GROUPS[1][place].into(),
        7 => GROUPS[2][place].into(),
        _ => place,
    }
}

impl Config {
    /// `is_part` means that the lowest bands have both channels.
    pub fn read(is_part: bool, bits: &mut BitReader) -> Result<Self> {
        let count = [15, 12, 9, 7][bits.size(2)?];
        let is_coarse = [bits.flag()?; 2];
        let start = if is_part { bits.size(3)? + 1 } else { 0 };
        Ok(Config { count, is_coarse, start })
    }

    /// The one for five channels from two.
    pub fn read_five(bits: &mut BitReader) -> Result<Self> {
        let count = [15, 12, 9, 7][bits.size(2)?];
        Ok(Config { count, is_coarse: [bits.flag()?, bits.flag()?], start: 0 })
    }
}

/// The values of a parameter for each band, at one or two times of a packet.
pub type Values = Vec<[f32; BANDS]>;

/// When the values change.
#[derive(Clone, Debug)]
pub struct Times {
    /// How many there are.
    count: usize,
    /// The slots where they jump. Without it, they go there in a line.
    jumps: Option<[usize; 2]>,
}

impl Times {
    pub fn read(bits: &mut BitReader) -> Result<Self> {
        let is_steep = bits.flag()?;
        let count = 1 + bits.size(1)?;
        let mut jumps = [0; 2];
        if is_steep {
            for jump in &mut jumps[..count] {
                *jump = bits.size(5)?;
            }
        }
        Ok(Times { count, jumps: is_steep.then_some(jumps) })
    }
}

/// The last values of a parameter, as they are in the packets.
pub type Before = [i32; 15];

fn read_steps(
    kind: Kind,
    config: &Config,
    times: &Times,
    before: &mut Before,
    bits: &mut BitReader,
) -> Result<Vec<Before>> {
    let is_coarse = config.is_coarse[usize::from(matches!(kind, Kind::Gamma))];
    let codes = &CODES[kind as usize][usize::from(is_coarse)];
    let start = group(config.count, config.start);
    let mut all = Vec::with_capacity(times.count);
    for _ in 0..times.count {
        let is_time = bits.flag()?;
        let mut last = 0;
        for i in start..config.count {
            let (base, codes) = match is_time {
                true => (before[i], &codes[2]),
                false => (last, &codes[usize::from(i > start)]),
            };
            last = base + i32::from(codes.read(bits)?);
            if last.abs() > 100 {
                return Err(INVALID);
            }
            before[i] = last;
        }
        all.push(*before);
    }
    Ok(all)
}

/// Gives the values of each band.
fn spread(config: &Config, steps: &[Before], value: impl Fn(usize, i32) -> f32) -> Values {
    let spread = |(time, steps): (usize, &Before)| {
        let values: [f32; 15] = std::array::from_fn(|i| value(15 * time + i, steps[i]));
        std::array::from_fn(|band| values[group(config.count, band)])
    };
    steps.iter().enumerate().map(spread).collect()
}

/// Reads beta 3 or gamma.
pub fn read(
    kind: Kind,
    config: &Config,
    times: &Times,
    before: &mut Before,
    bits: &mut BitReader,
) -> Result<Values> {
    let steps = read_steps(kind, config, times, before, bits)?;
    let gain = match kind {
        Kind::Gamma => 1638.0 / 16384.0 * if config.is_coarse[1] { 2.0 } else { 1.0 },
        _ => 0.125 * if config.is_coarse[0] { 2.0 } else { 1.0 },
    };
    Ok(spread(config, &steps, |_, step| step as f32 * gain))
}

/// Reads alpha and beta, for `COUNT` pairs of channels.
pub fn read_pairs<const COUNT: usize>(
    config: &Config,
    times: &Times,
    before: &mut [[Before; 2]; COUNT],
    bits: &mut BitReader,
) -> Result<[[Values; 2]; COUNT]> {
    let mut steps: [[Vec<Before>; 2]; COUNT] = std::array::from_fn(|_| Default::default());
    for (kind, which) in [(Kind::Alpha, 0), (Kind::Beta, 1)] {
        for (steps, before) in steps.iter_mut().zip(&mut *before) {
            steps[which] = read_steps(kind, config, times, &mut before[which], bits)?;
        }
    }
    let size = if config.is_coarse[0] { 2 } else { 1 };
    // How far alpha is from the next one of 0, 2 and -2, in steps of about 1/8. It is part of beta.
    let distance = |alpha: i32| {
        let size = (size * alpha - 16).clamp(-16, 16);
        size.abs().min(16 - size.abs()) as f32
    };
    let alpha = |_, step: i32| {
        let x = distance(step);
        let part = x * (0.2 - 0.009375 * x);
        let step = (size * step - 16).clamp(-16, 16);
        (if step.abs() > 8 { 2.0 - part } else { part }).copysign(step as f32)
    };
    Ok(steps.map(|[alphas, betas]| {
        let beta = |i: usize, step: i32| {
            let x = 8.0 - distance(alphas[i / 15][i % 15]);
            let step = (size * step).clamp(0, 8) as f32;
            step * (0.2 + 0.0375 * step) * (0.25 + x * (0.0375 + 0.00703125 * x))
        };
        [spread(config, &alphas, alpha), spread(config, &betas, beta)]
    }))
}

/// A parameter that changes from packet to packet.
#[derive(Clone, Debug)]
pub struct Smooth {
    last: [f32; BANDS],
}

impl Smooth {
    pub fn new() -> Self {
        Smooth { last: [0.0; BANDS] }
    }

    /// Gives the values for each slot of a packet.
    pub fn run(&mut self, values: &[[f32; BANDS]], times: &Times, slots: usize) -> Values {
        let mut output = Vec::with_capacity(slots);
        for slot in 0..slots {
            output.push(match times.jumps {
                Some(jumps) => match jumps[..times.count].partition_point(|&jump| jump <= slot) {
                    0 => self.last,
                    part => values[part - 1],
                },
                None => {
                    let middle = if times.count == 2 { slots / 2 } else { slots };
                    let (from, to, place) = match slot < middle {
                        true => (&self.last, &values[0], (slot + 1) as f32 / middle as f32),
                        false => (
                            &values[0],
                            &values[1],
                            (slot - middle + 1) as f32 / (slots - middle) as f32,
                        ),
                    };
                    std::array::from_fn(|band| from[band] + place * (to[band] - from[band]))
                }
            });
        }
        if let Some(&last) = values.last() {
            self.last = last;
        }
        output
    }
}

/// Makes a sound that is independent of its source, by filters that only change the phase. After
/// something loud, it gets quieter.
#[derive(Clone, Debug)]
pub struct Decorrelator {
    /// Which of the three sets of filters
    kind: usize,
    /// The last slots before and after the filters. The newest is first.
    inputs: VecDeque<Bands>,
    outputs: VecDeque<Bands>,
    peaks: [f32; 15],
    means: [f32; 15],
    falls: [f32; 15],
}

/// The factors of the filters for bands 0 to 6, 7 to 22 and the others.
const LOW: [[f32; 7]; 3] = [
    [0.5306, -0.4533, -0.6248, 0.0424, 0.4237, 0.4311, 0.1688],
    [-0.4178, 0.1082, -0.2368, -0.1014, -0.1052, -0.3528, 0.4665],
    [0.4007, 0.4747, 0.2611, -0.1211, -0.4248, -0.2989, -0.1932],
];
const MIDDLE: [[f32; 4]; 3] = [
    [0.5561, -0.3039, -0.5024, -0.1850],
    [0.0425, 0.3235, -0.1556, 0.4958],
    [-0.4361, 0.0345, 0.5215, -0.4178],
];
const HIGH: [[f32; 2]; 3] = [[0.5773, 0.3321], [0.2327, -0.3901], [-0.6057, 0.3804]];

impl Decorrelator {
    pub fn new(kind: usize) -> Self {
        Decorrelator {
            kind,
            inputs: vec![Bands::SILENT; 15].into(),
            outputs: vec![Bands::SILENT; 7].into(),
            peaks: [0.0; 15],
            means: [0.0; 15],
            falls: [0.0; 15],
        }
    }

    pub fn run(&mut self, input: &Bands) -> Bands {
        self.inputs.pop_back();
        self.inputs.push_front(*input);
        let mut output = Bands::SILENT;
        let parts: [(std::ops::Range<usize>, usize, &[f32]); 3] = [
            (0..7, 7, &LOW[self.kind]),
            (7..23, 10, &MIDDLE[self.kind]),
            (23..BANDS, 12, &HIGH[self.kind]),
        ];
        for (range, delay, factors) in parts {
            let count = factors.len();
            let mut add = |from: &Bands, factor: f32| {
                for band in range.clone() {
                    output.re[band] += factor * from.re[band];
                    output.im[band] += factor * from.im[band];
                }
            };
            for (i, &factor) in factors.iter().enumerate() {
                add(&self.inputs[delay + count - 1 - i], factor);
                add(&self.outputs[i], -factor);
            }
            add(&self.inputs[delay + count], 1.0);
        }
        self.outputs.pop_back();
        self.outputs.push_front(output);
        let mut levels = [0.0; 15];
        for band in 0..BANDS {
            let (x, y) = (input.re[band], input.im[band]);
            levels[group(15, band)] += x * x + y * y;
        }
        let gains: [f32; 15] = std::array::from_fn(|i| {
            self.peaks[i] = levels[i].max(0.765_928_3 * self.peaks[i]);
            self.means[i] += 0.25 * (levels[i] - self.means[i]);
            self.falls[i] += 0.25 * (self.peaks[i] - levels[i] - self.falls[i]);
            match 1.5 * self.falls[i] > self.means[i] {
                true => self.means[i] / (1.5 * (self.falls[i] + 1e-9)),
                false => 1.0,
            }
        });
        for band in 0..BANDS {
            let gain = gains[group(15, band)];
            output.re[band] *= gain;
            output.im[band] *= gain;
        }
        output
    }
}

/// Makes two channels from one.
#[derive(Clone, Debug)]
pub struct Splitter {
    decorrelator: Decorrelator,
    alpha: Smooth,
    beta: Smooth,
}

impl Splitter {
    pub fn new(kind: usize) -> Self {
        Splitter {
            decorrelator: Decorrelator::new(kind),
            alpha: Smooth::new(),
            beta: Smooth::new(),
        }
    }

    /// Splits a channel. The second one has the difference for the bands below `start`.
    pub fn run(
        &mut self,
        first: &mut [Bands],
        second: &mut [Bands],
        [alpha, beta]: [&Values; 2],
        times: &Times,
        start: usize,
    ) {
        let alpha = self.alpha.run(alpha, times, first.len());
        let beta = self.beta.run(beta, times, first.len());
        for (i, (x, z)) in first.iter_mut().zip(second).enumerate() {
            let mut input = *x;
            input.re.iter_mut().chain(&mut input.im).for_each(|value| *value *= 2.0);
            let noise = self.decorrelator.run(&input);
            let (alpha, beta) = (&alpha[i], &beta[i]);
            for band in 0..BANDS {
                let part = |x: f32, z: f32, y: f32| match band < start {
                    true => (x + z, x - z),
                    false => {
                        let side = x * alpha[band] + 0.5 * y * beta[band];
                        (x + side, x - side)
                    }
                };
                (x.re[band], z.re[band]) = part(x.re[band], z.re[band], noise.re[band]);
                (x.im[band], z.im[band]) = part(x.im[band], z.im[band], noise.im[band]);
            }
        }
    }
}

/// Makes five channels from two.
#[derive(Clone, Debug)]
pub struct Spreader {
    decorrelators: [Decorrelator; 3],
    values: Vec<Smooth>,
}

impl Spreader {
    pub fn new() -> Self {
        Spreader {
            decorrelators: [0, 1, 2].map(Decorrelator::new),
            values: vec![Smooth::new(); 15],
        }
    }

    /// Gives the left, left surround, right, right surround and center channel, without the last gains.
    pub fn run(&mut self, left: &[Bands], right: &[Bands], five: &Five) -> [Vec<Bands>; 5] {
        let times = &five.times;
        let product = |a: &Values, b: &Values| -> Values {
            let product =
                |(a, b): (&[f32; BANDS], &[f32; BANDS])| std::array::from_fn(|i| a[i] * b[i]);
            a.iter().zip(b).map(product).collect()
        };
        let g = &five.gammas;
        let [[alpha1, beta1], [alpha2, beta2]] = &five.pairs;
        let beta3 = &five.beta;
        // The gammas, then their products with alpha, then the betas
        let all = [
            g[0].clone(),
            g[1].clone(),
            g[2].clone(),
            g[3].clone(),
            g[4].clone(),
            g[5].clone(),
            product(&g[0], alpha1),
            product(&g[1], alpha1),
            product(&g[2], alpha2),
            product(&g[3], alpha2),
            beta1.clone(),
            beta2.clone(),
            beta3.clone(),
            product(beta3, alpha1),
            product(beta3, alpha2),
        ];
        let values: Vec<Values> = self
            .values
            .iter_mut()
            .zip(&all)
            .map(|(smooth, values)| smooth.run(values, times, left.len()))
            .collect();
        let mut output: [Vec<Bands>; 5] = Default::default();
        for (i, (left, right)) in left.iter().zip(right).enumerate() {
            let value = |which: usize, band: usize| values[which][i][band];
            const GAIN: f32 = 1.0 + std::f32::consts::SQRT_2;
            let mix = |a: &dyn Fn(usize) -> f32, b: &dyn Fn(usize) -> f32| Bands {
                re: std::array::from_fn(|k| GAIN * (left.re[k] * a(k) + right.re[k] * b(k))),
                im: std::array::from_fn(|k| GAIN * (left.im[k] * a(k) + right.im[k] * b(k))),
            };
            let sides =
                [mix(&|k| value(0, k), &|k| value(1, k)), mix(&|k| value(2, k), &|k| value(3, k))];
            let sum = |a: usize| move |k: usize| value(a, k) + value(a + 2, k) + value(a + 4, k);
            let whole = mix(&sum(0), &sum(1));
            let [first, second, third] = &mut self.decorrelators;
            let noises = [first.run(&sides[0]), second.run(&sides[1])];
            let common = third.run(&whole);
            for side in 0..2 {
                let tilt = mix(&|k| value(6 + 2 * side, k), &|k| value(7 + 2 * side, k));
                let (mut front, mut back) = (Bands::SILENT, Bands::SILENT);
                for k in 0..BANDS {
                    let (b, b3, b3a) = (value(10 + side, k), value(12, k), value(13 + side, k));
                    let part = |x: f32, tilt: f32, y: f32, y2: f32| {
                        let diff = tilt + y * b + 0.5 * y2 * b3a;
                        let sum = x + 0.5 * y2 * b3;
                        (0.5 * (sum + diff), 0.5 * (sum - diff))
                    };
                    (front.re[k], back.re[k]) =
                        part(sides[side].re[k], tilt.re[k], noises[side].re[k], common.re[k]);
                    (front.im[k], back.im[k]) =
                        part(sides[side].im[k], tilt.im[k], noises[side].im[k], common.im[k]);
                }
                output[2 * side].push(front);
                output[2 * side + 1].push(back);
            }
            let mut center = mix(&|k| value(4, k), &|k| value(5, k));
            for k in 0..BANDS {
                center.re[k] -= 0.5 * common.re[k] * value(12, k);
                center.im[k] -= 0.5 * common.im[k] * value(12, k);
            }
            output[4].push(center);
        }
        output
    }
}
