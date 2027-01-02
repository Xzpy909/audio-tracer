//! Makes the high bands from the low ones, and undoes the companding.

use super::aspx::Envelopes;
use super::element::Companding;
use super::tables::ASPX_RANDOM;
use crate::ac3::filter_bank::{Bands, BANDS};

/// How many slots before the first one are needed to look back.
const BACK: usize = 4;

/// The slots of a channel, and what is kept of the last packet.
#[derive(Clone, Debug)]
pub struct Channel {
    /// The slots of a packet, after some of the ones before.
    slots: Vec<Bands>,
    /// How many slots the output comes later.
    lag: usize,
    /// The slots that were already made after the last packet.
    made: Vec<Bands>,
    /// How tonal each group of noise stays.
    chirps: Vec<f32>,
    modes: Vec<u8>,
    /// The bands with a tone at the end of the last packet.
    tones: [bool; BANDS],
    /// Something loud started at the end of the last packet.
    starts: bool,
    /// The edges of the last packet, and the places in the tables of noise and waves.
    edges: (usize, usize, usize),
    noise: [usize; BANDS],
    turn: usize,
}

type Complex = (f32, f32);

fn product(a: Complex, b: Complex) -> Complex {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn conjugate(a: Complex) -> Complex {
    (a.0, -a.1)
}

fn power(a: Complex) -> f32 {
    a.0 * a.0 + a.1 * a.1
}

impl Bands {
    fn get(&self, band: usize) -> Complex {
        (self.re[band], self.im[band])
    }
}

/// The exponent for companding
const ALPHA: f32 = 0.65;

/// Undoes the companding of some channels with their envelopes. `width` is the number of slots for each
/// one of an envelope.
pub fn expand(
    settings: &Companding,
    channels: &mut [Option<Channel>],
    envelopes: &[(usize, Envelopes)],
    width: usize,
) {
    let mut all = Vec::new();
    for &place in settings.places {
        let of_place = envelopes.iter().find(|(other, _)| *other == place);
        let (Some((_, envelopes)), Some(channel)) = (of_place, &channels[place]) else { continue };
        let times = &envelopes.times;
        let slots = times[0] * width + BACK..times[times.len() - 1] * width + BACK;
        let bands = settings.start..envelopes.bands.fine[0];
        let level = |slot: &Bands| {
            let level = |band: usize| {
                let (x, y) = (slot.re[band].abs(), slot.im[band].abs());
                x.max(y) + 0.5 * x.min(y)
            };
            0.9105 / bands.len() as f32 * bands.clone().map(level).sum::<f32>()
        };
        let levels: Vec<f32> = channel.slots[slots.clone()].iter().map(level).collect();
        all.push((place, slots, bands, levels));
    }
    let gain = |level: f32| 2.0 * (level / 16384.0).powf((1.0 - ALPHA) / ALPHA);
    let mean = |values: &[f32]| values.iter().sum::<f32>() / values.len() as f32;
    if settings.is_shared {
        let count = all.iter().map(|one| one.3.len()).min().unwrap_or(0);
        let of_slot =
            |i: usize| all.iter().map(|one| gain(one.3[i])).sum::<f32>() / all.len() as f32;
        let mut gains: Vec<f32> = (0..count).map(of_slot).collect();
        if !settings.is_on[0] {
            let mean = if settings.has_mean { mean(&gains) } else { 1.0 };
            gains.fill(mean);
        }
        all.iter_mut().for_each(|one| one.3.clone_from(&gains));
    } else {
        for (one, &is_on) in all.iter_mut().zip(&settings.is_on) {
            let gains = &mut one.3;
            if is_on {
                gains.iter_mut().for_each(|level| *level = gain(*level));
            } else {
                let mean = if settings.has_mean { gain(mean(gains)) } else { 1.0 };
                gains.fill(mean);
            }
        }
    }
    for (place, slots, bands, gains) in all {
        let Some(channel) = &mut channels[place] else { continue };
        for (slot, gain) in channel.slots[slots].iter_mut().zip(gains) {
            for band in bands.clone() {
                slot.re[band] *= gain;
                slot.im[band] *= gain;
            }
        }
    }
}

/// How much of a source is taken out to make it less tonal: the factors for one and two steps of two
/// slots before.
fn predict(slots: &[Bands], band: usize) -> [Complex; 2] {
    let mut sums = [[(0.0, 0.0); 3]; 3];
    for i in (BACK..slots.len()).step_by(2) {
        let x: [Complex; 3] = std::array::from_fn(|back| slots[i - 2 * back].get(band));
        for (sums, &a) in sums.iter_mut().zip(&x) {
            for (sum, &b) in sums.iter_mut().zip(&x).skip(1) {
                let (re, im) = product(a, conjugate(b));
                *sum = (sum.0 + re, sum.1 + im);
            }
        }
    }
    let none = [(0.0, 0.0); 2];
    let one = sums[1][1].0;
    let divisor = sums[2][2].0 * one - power(sums[1][2]) / (1.0 + 1.0 / 1048576.0);
    let mut second = (0.0, 0.0);
    if divisor != 0.0 {
        let (a, b) = (product(sums[0][1], sums[1][2]), sums[0][2]);
        second = ((a.0 - b.0 * one) / divisor, (a.1 - b.1 * one) / divisor);
    }
    if one == 0.0 {
        return none;
    }
    let turned = product(second, conjugate(sums[1][2]));
    let first = (-(sums[0][1].0 + turned.0) / one, -(sums[0][1].1 + turned.1) / one);
    let is_fine = power(first) < 16.0 && power(second) < 16.0;
    if is_fine {
        [first, second]
    } else {
        none
    }
}

/// The gains that take the slope out of some bands. The slope is a polynomial with four terms.
fn flatten(slots: &[Bands], count: usize) -> Vec<f32> {
    let level = |band: usize| {
        let sum: f32 = slots.iter().map(|slot| power(slot.get(band))).sum();
        10.0 * f64::from(sum / slots.len() as f32 + 1.0).log10()
    };
    let levels: Vec<f64> = (0..count).map(level).collect();
    let mean = levels.iter().sum::<f64>() / count as f64;
    // Polynomials that are independent of each other for these bands
    let mut slope = vec![0.0; count];
    let mut parts: Vec<Vec<f64>> = Vec::new();
    for order in 0..4.min(count) {
        let mut part: Vec<f64> = (0..count)
            .map(|band| (2.0 * band as f64 / count as f64 - 1.0).powi(order as i32))
            .collect();
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        for other in &parts {
            let share = dot(&part, other);
            part.iter_mut().zip(other).for_each(|(x, y)| *x -= share * y);
        }
        let size = dot(&part, &part).sqrt();
        part.iter_mut().for_each(|x| *x /= size);
        let share = dot(&part, &levels);
        slope.iter_mut().zip(&part).for_each(|(x, y)| *x += share * y);
        parts.push(part);
    }
    slope.iter().map(|slope| 10f64.powf((mean - slope) / 20.0) as f32).collect()
}

/// The gains of each band for an envelope.
struct Gains {
    signal: Vec<f32>,
    noise: Vec<f32>,
    tone: Vec<f32>,
}

impl Channel {
    /// `slots` is the number of slots in a packet.
    pub fn new(slots: usize, lag: usize) -> Self {
        Channel {
            slots: vec![Bands::SILENT; slots + lag + BACK],
            lag,
            made: vec![Bands::SILENT; lag],
            chirps: Vec::new(),
            modes: Vec::new(),
            tones: [false; BANDS],
            starts: false,
            edges: (0, 0, 0),
            noise: [0; BANDS],
            turn: 0,
        }
    }

    /// Takes the slots of a packet.
    pub fn push(&mut self, new: &[Bands]) {
        self.slots.copy_within(new.len().., 0);
        let keep = self.slots.len() - new.len();
        self.slots[keep..].copy_from_slice(new);
    }

    /// Gives the slots, with new high bands if there are envelopes.
    pub fn run(&mut self, envelopes: Option<&Envelopes>, width: usize) -> Vec<Bands> {
        let count = self.slots.len() - self.lag - BACK;
        let mut output = self.slots[BACK..BACK + count].to_vec();
        let Some(envelopes) = envelopes else {
            self.made.fill(Bands::SILENT);
            self.chirps.clear();
            self.modes.clear();
            self.tones = [false; BANDS];
            self.edges = (0, 0, 0);
            return output;
        };
        let bands = &envelopes.bands;
        let first = bands.fine[0];
        let mut made = std::mem::take(&mut self.made);
        made.resize(count + self.lag, Bands::SILENT);
        self.make(envelopes, width, &mut made);
        for (i, (slot, made)) in output.iter_mut().zip(&made).enumerate() {
            if envelopes.replaced.get(i / width) == Some(&true) {
                continue;
            }
            // The packet can have lines here too.
            for band in first..BANDS {
                slot.re[band] += made.re[band];
                slot.im[band] += made.im[band];
            }
        }
        self.made = made.split_off(count);
        output
    }

    /// Makes the high bands.
    fn make(&mut self, envelopes: &Envelopes, width: usize, made: &mut [Bands]) {
        let bands = &envelopes.bands;
        let times = &envelopes.times;
        let (first, last) = (bands.fine[0], bands.fine[bands.fine.len() - 1]);
        let range = times[0] * width..(times[times.len() - 1] * width).min(made.len());
        if self.edges != (bands.base, first, last) {
            self.edges = (bands.base, first, last);
            self.noise = [0; BANDS];
        }
        self.update_chirps(&envelopes.modes);
        let flat = envelopes
            .config
            .is_flat
            .then(|| flatten(&self.slots[range.start + BACK..range.end + BACK], first));
        let mut band = first;
        for patch in &bands.patches {
            for from in patch.from..patch.from + patch.count {
                if band >= last {
                    break;
                }
                let group = bands.noise[1..].partition_point(|&edge| edge <= band);
                let chirp = self.chirps.get(group).copied().unwrap_or(0.0);
                let factors = predict(&self.slots, from);
                let (one, two) = (factors[0], factors[1]);
                let (one, two) = ((one.0 * chirp, one.1 * chirp), {
                    let chirp = chirp * chirp;
                    (two.0 * chirp, two.1 * chirp)
                });
                let gain = flat.as_ref().map_or(1.0, |gains| 1.0 / gains[from]);
                for i in range.clone() {
                    let x = self.slots[i + BACK].get(from);
                    let y = product(one, self.slots[i + BACK - 2].get(from));
                    let z = product(two, self.slots[i + BACK - 4].get(from));
                    made[i].re[band] = (x.0 + y.0 + z.0) * gain;
                    made[i].im[band] = (x.1 + y.1 + z.1) * gain;
                }
                band += 1;
            }
        }
        for slot in &mut made[range.clone()] {
            slot.re[band..].fill(0.0);
            slot.im[band..].fill(0.0);
            slot.re[..first].fill(0.0);
            slot.im[..first].fill(0.0);
        }
        // Each packet goes on from the last place of each band, and not from the next one.
        let count = last - first;
        for (k, place) in self.noise[..count].iter_mut().enumerate() {
            *place = (*place + k + 1) % ASPX_RANDOM.len();
        }
        let start = envelopes.start;
        let before_start = self.starts;
        for i in 0..times.len() - 1 {
            let slots = times[i] * width..(times[i + 1] * width).min(made.len());
            let has_loud = start == Some(i) || before_start && i == 0;
            let is_late = start.is_none_or(|start| i >= start) || before_start;
            let mut tones = [false; BANDS];
            for (edges, &has_tone) in bands.fine.windows(2).zip(&envelopes.tones) {
                let middle = (edges[0] + edges[1] - 2 * first) / 2 + first;
                tones[middle] = has_tone && (is_late || self.tones[middle]);
            }
            let gains = self.find_gains(envelopes, i, &made[slots.clone()], &tones, has_loud);
            for slot in &mut made[slots] {
                self.turn = (self.turn + 1) % 4;
                let wave = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][self.turn];
                for (k, band) in (first..last).enumerate() {
                    let random = ASPX_RANDOM[self.noise[k] % ASPX_RANDOM.len()];
                    self.noise[k] += last - first;
                    let (signal, noise, tone) = (gains.signal[k], gains.noise[k], gains.tone[k]);
                    let sign = if band % 2 == 1 { -tone } else { tone };
                    slot.re[band] = slot.re[band] * signal - random.0 * noise - wave.0 * tone;
                    slot.im[band] = slot.im[band] * signal - random.1 * noise - wave.1 * sign;
                }
            }
            // The next envelope looks at the last packet, and not at this one.
            if i == times.len() - 2 {
                self.tones = tones;
            }
        }
        for place in &mut self.noise[..count] {
            *place = (*place + ASPX_RANDOM.len() - count) % ASPX_RANDOM.len();
        }
        self.starts = start == Some(times.len() - 1);
    }

    fn update_chirps(&mut self, modes: &[u8]) {
        self.chirps.resize(modes.len(), 0.0);
        self.modes.resize(modes.len(), 0);
        for ((chirp, before), &mode) in self.chirps.iter_mut().zip(&mut self.modes).zip(modes) {
            let new = match (mode, *before) {
                (0, 1) | (1, 0) => 0.6,
                (0, _) => 0.0,
                (1, _) => 0.75,
                (2, _) => 0.9,
                _ => 0.98,
            };
            let share = if new < *chirp { 0.75 } else { 0.90625 };
            let new = share * new + (1.0 - share) * *chirp;
            *chirp = if new < 0.015625 { 0.0 } else { new };
            *before = mode;
        }
    }

    /// Compares an envelope with what was copied up.
    fn find_gains(
        &self,
        envelopes: &Envelopes,
        envelope: usize,
        slots: &[Bands],
        tones: &[bool; BANDS],
        has_loud: bool,
    ) -> Gains {
        let bands = &envelopes.bands;
        let (first, last) = (bands.fine[0], bands.fine[bands.fine.len() - 1]);
        let count = last - first;
        let divisor = slots.len().max(1) as f32;
        let measure =
            |band: usize| slots.iter().map(|slot| power(slot.get(band))).sum::<f32>() / divisor;
        let mut levels: Vec<f32> = (first..last).map(measure).collect();
        // The goals for each band
        let (mut goals, mut noises) = (vec![0.0; count], vec![0.0; count]);
        let mut has_tone = vec![false; count];
        let edges = if envelopes.is_fine[envelope] { &bands.fine } else { &bands.coarse };
        for (pair, &goal) in edges.windows(2).zip(&envelopes.signal[envelope]) {
            let range = pair[0] - first..pair[1] - first;
            goals[range.clone()].fill(goal);
            has_tone[range.clone()].fill(tones[pair[0]..pair[1]].contains(&true));
            if !envelopes.config.is_fine {
                let levels = &mut levels[range];
                let mean = levels.iter().sum::<f32>() / levels.len() as f32;
                levels.fill(mean);
            }
        }
        let time = envelopes.times[envelope];
        let time = envelopes.noise_times[1..].partition_point(|&end| end <= time);
        let time = time.min(envelopes.noise.len() - 1);
        for (pair, &level) in bands.noise.windows(2).zip(&envelopes.noise[time]) {
            noises[pair[0] - first..pair[1] - first].fill(level);
        }
        let mut gains = Gains {
            signal: Vec::with_capacity(count),
            noise: Vec::with_capacity(count),
            tone: Vec::with_capacity(count),
        };
        for i in 0..count {
            let (goal, noise, level) = (goals[i], noises[i], 1.0 + levels[i]);
            let share = goal / (1.0 + noise);
            gains.tone.push(if tones[first + i] { share.sqrt() } else { 0.0 });
            gains.noise.push((share * noise).sqrt());
            gains.signal.push(match (has_tone[i], has_loud) {
                (true, _) => (share * noise / level).sqrt(),
                (false, true) => (goal / level).sqrt(),
                (false, false) => (share / level).sqrt(),
            });
        }
        for pair in bands.limits.windows(2) {
            let range = pair[0] - first..pair[1] - first;
            let goal: f32 = goals[range.clone()].iter().sum();
            let level: f32 = 1e-12 + levels[range.clone()].iter().sum::<f32>();
            let limit = match envelopes.config.has_limit {
                true => ((goal / level).sqrt() * 1.41254).min(1e5),
                false => 1e5,
            };
            let mut sum = 1e-12;
            for i in range.clone() {
                let (signal, noise) = (&mut gains.signal[i], &mut gains.noise[i]);
                *noise = noise.min(*noise * limit / *signal);
                *signal = signal.min(limit);
                sum += levels[i] * *signal * *signal + gains.tone[i] * gains.tone[i];
                if gains.tone[i] == 0.0 && !has_loud {
                    sum += *noise * *noise;
                }
            }
            let boost = ((1e-12 + goal) / sum).sqrt().min(1.584_893_2);
            for i in range {
                gains.signal[i] *= boost;
                gains.noise[i] *= boost;
                gains.tone[i] *= boost;
            }
        }
        gains
    }
}
