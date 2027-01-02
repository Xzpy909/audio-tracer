//! The kind of AMR for telephones, with 8 kHz.

mod gains;
mod lines;
mod noise;
mod post;
mod pulses;
mod tables;

use super::fixed::*;
use super::pause::State;
use super::Kind;
use crate::bits::BitReader;
use crate::error::Result;
use gains::{median, Gains};
pub use lines::filter;
use lines::Lines;
use noise::Noise;
use post::{keep_loudness, PostFilter};
use pulses::Spreader;

/// The samples of a packet, and of each of its four parts.
pub const PACKET: usize = 160;
const PART: usize = 40;
const ORDER: usize = 10;
const FILTER: usize = ORDER + 1;
/// The most codes that a packet has.
const CODES: usize = 57;

/// The places of the bitrates in tables.
const R475: usize = 0;
const R515: usize = 1;
const R590: usize = 2;
const R670: usize = 3;
const R740: usize = 4;
const R795: usize = 5;
const R1020: usize = 6;
const R1220: usize = 7;

/// The bits of each code.
#[rustfmt::skip]
const SIZES: [&[u8]; 8] = [
    &[8, 8, 7, 8, 7, 2, 8, 4, 7, 2, 4, 7, 2, 8, 4, 7, 2],
    &[8, 8, 7, 8, 7, 2, 6, 4, 7, 2, 6, 4, 7, 2, 6, 4, 7, 2, 6],
    &[8, 9, 9, 8, 9, 2, 6, 4, 9, 2, 6, 8, 9, 2, 6, 4, 9, 2, 6],
    &[8, 9, 9, 8, 11, 3, 7, 4, 11, 3, 7, 8, 11, 3, 7, 4, 11, 3, 7],
    &[8, 9, 9, 8, 13, 4, 7, 5, 13, 4, 7, 8, 13, 4, 7, 5, 13, 4, 7],
    &[9, 9, 9, 8, 13, 4, 4, 5, 6, 13, 4, 4, 5, 8, 13, 4, 4, 5, 6, 13, 4, 4, 5],
    &[
        8, 9, 9, 8, 1, 1, 1, 1, 10, 10, 7, 7, 5, 1, 1, 1, 1, 10, 10, 7, 7, 8, 1, 1, 1, 1, 10, 10, 7,
        7, 5, 1, 1, 1, 1, 10, 10, 7, 7,
    ],
    &[
        7, 8, 9, 8, 6, 9, 4, 4, 4, 4, 4, 4, 3, 3, 3, 3, 3, 5, 6, 4, 4, 4, 4, 4, 4, 3, 3, 3, 3, 3, 5, 9,
        4, 4, 4, 4, 4, 4, 3, 3, 3, 3, 3, 5, 6, 4, 4, 4, 4, 4, 4, 3, 3, 3, 3, 3, 5,
    ],
];
const NOISE_SIZES: [u8; 5] = [3, 8, 9, 9, 6];

/// Encoders send this packet to start again. The second number is how many codes the first half has.
#[rustfmt::skip]
const RESTARTS: [(&[i16], usize); 8] = [
    (&[248, 157, 28, 102, 0, 3, 40, 15, 56, 1, 15, 49, 2, 8, 15, 38, 3], 7),
    (&[248, 157, 28, 102, 0, 3, 55, 15, 0, 3, 5, 15, 55, 3, 55, 15, 35, 3, 31], 7),
    (&[248, 227, 47, 189, 0, 3, 55, 15, 1, 3, 15, 96, 249, 3, 55, 15, 0, 3, 55], 7),
    (&[248, 227, 47, 189, 2, 7, 0, 15, 152, 7, 97, 96, 1477, 7, 0, 15, 792, 7, 0], 7),
    (&[248, 227, 47, 189, 6, 15, 0, 27, 520, 15, 98, 96, 7078, 15, 0, 27, 6, 15, 0], 7),
    (&[
        194, 227, 47, 189, 6, 15, 10, 0, 57, 7176, 7, 10, 11, 99, 4518, 15, 1, 0, 57, 2464, 15, 2, 1,
    ], 8),
    (&[
        248, 227, 47, 69, 0, 0, 0, 0, 0, 0, 0, 0, 27, 0, 1, 0, 1, 806, 206, 126, 81, 98, 0, 0, 0, 0,
        346, 857, 118, 0, 27, 0, 0, 0, 0, 380, 533, 56, 48,
    ], 12),
    (&[
        4, 42, 219, 150, 42, 342, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 54, 11, 0, 15, 14, 12, 13, 0, 1,
        5, 7, 1, 8, 36, 0, 1, 0, 5, 6, 1, 2, 4, 7, 4, 2, 3, 54, 11, 0, 2, 4, 0, 3, 6, 1, 7, 6, 5, 0,
    ], 18),
];

/// The longest time after which sound repeats, in samples.
const LONGEST: usize = 143;
/// The old sound that is needed: that and a bit more for the filter.
const OLD: usize = LONGEST + 11;
/// The highest gain for repeated pulses.
const SHARPEST: i16 = 13017;

/// What both speech and noise change.
#[derive(Clone, Debug)]
struct Speech {
    lines: lines::Memory,
    gains: Gains,
    /// The last output of the filter.
    synthesis: [i16; ORDER],
}

#[derive(Clone, Debug)]
pub struct Decoder {
    speech: Speech,
    noise: Noise,
    post: PostFilter,
    rate: usize,
    /// Whether the last packet was one to start again.
    restarted: bool,
    /// The loudness of the last parts.
    loudness: [i16; 9],
    mean_lines: Lines,
    now: Now,
}

/// What is forgotten when noise starts.
#[derive(Clone, Debug)]
struct Now {
    /// The sound before the filter, with room for the next part.
    sound: [i16; OLD + PART],
    cosines: Lines,
    sharpness: i16,
    lag: i16,
    was_missing: bool,
    /// Goes up with each missing packet, but not over 6.
    missing: usize,
    pitch_gains: [i16; 9],
    background: Background,
    random: i16,
    steadiness: Steadiness,
    spreader: Spreader,
}

impl Now {
    fn new() -> Self {
        Now {
            sound: [0; OLD + PART],
            cosines: tables::FIRST_LINES,
            sharpness: 0,
            lag: 40,
            was_missing: false,
            missing: 0,
            pitch_gains: [0; 9],
            background: Background { loudness: [0; 60], noisy: 0, unvoiced: 0 },
            random: 21845,
            steadiness: Steadiness { gains: [0; 7], changed: 0, steady: 0 },
            spreader: Spreader::new(),
        }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder {
            speech: Speech {
                lines: lines::Memory::new(),
                gains: Gains::new(),
                synthesis: [0; ORDER],
            },
            noise: Noise::new(),
            post: PostFilter::new(),
            rate: 0,
            restarted: true,
            loudness: [0; 9],
            mean_lines: tables::MEAN_LINES_1220,
            now: Now::new(),
        }
    }

    /// Decodes a packet. The bitrate is the number in its first byte.
    pub fn decode(&mut self, kind: Kind, rate: usize, bits: &mut BitReader) -> Result<Vec<i32>> {
        let mut codes = [0; CODES];
        let mut rate = rate;
        let mut restart = false;
        match kind {
            Kind::Speech | Kind::BadSpeech => {
                read_codes(rate, bits, &mut codes)?;
                let (start, half) = RESTARTS[rate];
                if self.restarted && codes[..half] == start[..half] {
                    *self = Decoder::new();
                    return Ok(vec![8; PACKET]);
                }
                restart = !self.restarted && codes.starts_with(start);
            }
            Kind::NoiseStart | Kind::Noise | Kind::BadNoise => {
                for (code, size) in codes.iter_mut().zip(NOISE_SIZES) {
                    *code = bits.bits(size.into())? as i16;
                }
                // Four bits are left: whether it only starts, and the bitrate of the speech.
                bits.skip(1)?;
                rate = (bits.bits(3)?.reverse_bits() >> 29) as usize;
            }
            Kind::Missing => rate = self.rate,
        }
        let (mut samples, filters) = self.sound(kind, rate, &mut codes);
        self.post.apply(rate, &mut samples, &filters);
        if restart {
            *self = Decoder::new();
        } else {
            self.restarted = false;
            self.rate = rate;
        }
        Ok(samples.iter().map(|&sample| i32::from(sample & !7)).collect())
    }

    fn sound(
        &mut self,
        kind: Kind,
        rate: usize,
        codes: &mut [i16; CODES],
    ) -> ([i16; PACKET], [[i16; FILTER]; 4]) {
        let last_state = self.noise.pause.state;
        let state = self.noise.pause.next_state(kind);
        if state != State::Speech {
            self.speech.lines = lines::Memory::new();
            self.speech.gains.forget();
            self.now = Now::new();
            let (samples, filter) = self.noise.make(state, rate, codes, &mut self.speech);
            self.now.steadiness = Steadiness { gains: [0; 7], changed: 20, steady: 0 };
            self.now.cosines = lines::cosines(&self.speech.lines.last);
            self.follow_lines();
            self.noise.pause.state = state;
            return (samples, [filter; 4]);
        }

        let missing = kind != Kind::Speech;
        let now = &mut self.now;
        if kind == Kind::Missing {
            *codes = noise::make_up(&mut now.random, SIZES[rate]);
        }
        now.missing = match now.missing {
            old if missing => (old + 1).min(6),
            6 => 5,
            _ => 0,
        };
        if last_state != State::Speech {
            now.missing = 5;
            now.was_missing = last_state == State::Fading;
        }

        let old_lines = self.speech.lines.last;
        let mut codes = &codes[..];
        let mut take = |count: usize| {
            let (now, next) = codes.split_at(count);
            codes = next;
            now
        };
        let (middle, cosines) = if rate == R1220 {
            let codes = take(5);
            let [middle, last] = self.speech.lines.read_two((!missing).then_some(codes));
            (Some(lines::cosines(&middle)), lines::cosines(&last))
        } else {
            let codes = take(3);
            let lines = self.speech.lines.read(rate, false, (!missing).then_some(codes));
            (None, lines::cosines(&lines))
        };
        let filters = lines::filters(&now.cosines, middle.as_ref(), &cosines);
        now.cosines = cosines;

        // These bitrates have so few bits that noise needs more help.
        let low = matches!(rate, R475 | R515 | R590);
        let noisy = now.background.noisy > 1;
        let unvoiced = now.background.unvoiced;
        let unsafe_part = missing || now.was_missing;
        let gains = &mut self.speech.gains;
        let mut samples = [0; PACKET];
        let mut both_gains = 0;
        for (part, output) in samples.chunks_exact_mut(PART).enumerate() {
            // The sound that repeats
            let whole = part == 0 || part == 2 && !matches!(rate, R475 | R515);
            let code = take(1)[0];
            let (mut lag, mut fraction) = read_lag(rate, code, whole, now.lag);
            if missing {
                let longer = rate != R1220 && now.lag < LONGEST as i16;
                let guess = now.lag + i16::from(longer);
                if !(noisy && unvoiced > 4 && low) {
                    lag = guess;
                }
                fraction = 0;
            } else if rate == R1220 && !whole && code >= 61 {
                (lag, fraction) = (now.lag, 0);
            }
            repeat(&mut now.sound, lag as usize, fraction);

            // The pulses, which repeat too if the sound does it quickly
            let mut pitch_gain = 0;
            if rate == R1220 {
                let code = take(1)[0];
                let gain = match missing {
                    true => gains.guess_pitch(now.missing),
                    false => gains.read_pitch(rate, code),
                };
                pitch_gain = gains.add_pitch(gain, missing, now.was_missing);
            }
            let mut pulses = pulses::read(rate, part, take(pulse_codes(rate)));
            let sharpness = if rate == R1220 { pitch_gain } else { now.sharpness };
            let sharpness = sharpness.saturating_mul(2);
            for i in lag as usize..PART {
                pulses[i] = pulses[i].saturating_add(mul(pulses[i - lag as usize], sharpness));
            }

            let pulse_gain;
            if matches!(rate, R795 | R1220) {
                if rate == R795 {
                    let code = take(1)[0];
                    let gain = match missing {
                        true => gains.guess_pitch(now.missing),
                        false => gains.read_pitch(rate, code),
                    };
                    pitch_gain = gains.add_pitch(gain, missing, now.was_missing);
                }
                let code = take(1)[0];
                pulse_gain = match missing {
                    true => gains.guess_pulses(now.missing),
                    false => gains.read_pulses(rate, code, &pulses),
                };
            } else {
                if rate != R475 || part % 2 == 0 {
                    both_gains = take(1)[0];
                }
                (pitch_gain, pulse_gain) = match missing {
                    true => (gains.guess_pitch(now.missing), gains.guess_pulses(now.missing)),
                    false => gains.read_both(rate, both_gains, &pulses, part % 2 == 1),
                };
                pitch_gain = gains.add_pitch(pitch_gain, missing, now.was_missing);
            }
            let pulse_gain = gains.add_pulses(pulse_gain, missing, now.was_missing);

            // How much the repeated sound is made stronger
            let mut strength = if rate == R1220 { pitch_gain } else { pitch_gain.min(SHARPEST) };
            if rate == R1020 && (if missing { lag } else { now.lag }) > 45 {
                strength >>= 2;
            }
            if rate != R475 || part % 2 == 1 {
                now.sharpness = pitch_gain.min(SHARPEST);
            }
            let strength = strength.saturating_mul(2);
            let mut heard: [i16; PART] = now.sound[OLD..].try_into().expect("this is one part");
            let stronger = (strength > 16384).then(|| {
                heard.map(|sample| {
                    let product = wide(mul(sample, strength), pitch_gain);
                    round(if rate == R1220 { product >> 1 } else { product })
                })
            });

            if !missing {
                now.pitch_gains.rotate_left(1);
                now.pitch_gains[8] = pitch_gain;
            }
            if unsafe_part && noisy && low {
                if pitch_gain > 12288 {
                    pitch_gain = ((pitch_gain - 12288) >> 1) + 12288;
                }
                pitch_gain = pitch_gain.min(14745);
            }
            let lines = lines::at_part(&old_lines, &self.speech.lines.last, part);
            let help = unsafe_part && noisy && low;
            let steady_gain =
                now.steadiness.mix(pulse_gain, &lines, &self.mean_lines, help, unvoiced);
            let heard_gain =
                if matches!(rate, R740 | R795 | R1220) { pulse_gain } else { steady_gain };

            let (pitch_part, left) =
                if rate <= R1020 { (pitch_gain, 1) } else { (pitch_gain >> 1, 2) };
            let mix = |sound: &mut [i16], pulses: &[i16; PART], gain: i16| {
                for (sample, &pulse) in sound.iter_mut().zip(pulses) {
                    *sample = round(shift(mac(wide(*sample, pitch_part), pulse, gain), left));
                }
            };
            mix(&mut now.sound[OLD..], &pulses, pulse_gain);
            let always = low && unvoiced > 3 && noisy && missing;
            now.spreader.apply(rate, &mut pulses, heard_gain, pitch_gain, always);
            mix(&mut heard, &pulses, heard_gain);

            // Loud noises after missing packets are made quieter.
            let (root, right) = noise::root(energy(&heard) >> 1);
            let loudness = (shift(root, -(right + 15)) >> 2) as i16;
            if help && unvoiced > 5 && now.missing < 4 {
                limit(&mut heard, loudness, &self.loudness, unvoiced < 7 || now.was_missing);
            }
            if !(noisy && unsafe_part && now.missing < 4) {
                self.loudness.rotate_left(1);
                self.loudness[8] = loudness;
            }

            let mut excitation = heard;
            if let Some(stronger) = stronger {
                for (sample, more) in excitation.iter_mut().zip(stronger) {
                    *sample = sample.saturating_add(more);
                }
                keep_loudness(&heard, &mut excitation);
            }
            if synthesize(&filters[part], &excitation, output, &self.speech.synthesis) {
                // It was too loud, so everything is done again with less.
                now.sound.iter_mut().for_each(|sample| *sample >>= 2);
                let heard = heard.map(|sample| sample >> 2);
                synthesize(&filters[part], &heard, output, &self.speech.synthesis);
            }
            self.speech.synthesis.copy_from_slice(&output[PART - ORDER..]);
            now.sound.copy_within(PART.., 0);
            now.lag = lag;
        }

        now.background.follow(&now.pitch_gains, &samples);
        now.was_missing = missing;
        self.noise.remember(&self.speech.lines.last, &samples);
        self.follow_lines();
        self.noise.pause.state = State::Speech;
        (samples, filters)
    }

    fn follow_lines(&mut self) {
        for (mean, &line) in self.mean_lines.iter_mut().zip(&self.speech.lines.last) {
            *mean = round(mac(msu(i32::from(*mean) << 16, 5243, *mean), 5243, line));
        }
    }
}

/// Puts the bits where they belong, and reads the codes from them.
fn read_codes(rate: usize, bits: &mut BitReader, codes: &mut [i16; CODES]) -> Result<()> {
    let order: &[u8] = match rate {
        R475 => &tables::ORDER_475,
        R515 => &tables::ORDER_515,
        R590 => &tables::ORDER_590,
        R670 => &tables::ORDER_670,
        R740 => &tables::ORDER_740,
        R795 => &tables::ORDER_795,
        R1020 => &tables::ORDER_1020,
        _ => &tables::ORDER_1220,
    };
    let mut sorted = [false; 244];
    for &place in order {
        sorted[usize::from(place)] = bits.flag()?;
    }
    let mut sorted = sorted.iter();
    for (code, &size) in codes.iter_mut().zip(SIZES[rate]) {
        *code = sorted.by_ref().take(size.into()).fold(0, |code, &bit| code << 1 | i16::from(bit));
    }
    Ok(())
}

/// How many codes the pulses of a part have.
fn pulse_codes(rate: usize) -> usize {
    match rate {
        R1020 => 7,
        R1220 => 10,
        _ => 2,
    }
}

/// Reads after which time the sound repeats: in samples, and sixths of them. It is either
/// stored whole, or as the change from the last one.
fn read_lag(rate: usize, code: i16, whole: bool, last: i16) -> (i16, i16) {
    let longest = LONGEST as i16;
    if rate == R1220 {
        if whole {
            return match code {
                ..463 => ((code + 5) / 6 + 17, code - (code + 5) / 6 * 6 + 3),
                _ => (code - 368, 0),
            };
        }
        let least = (last - 5).max(18).min(longest - 9);
        let change = (code + 5) / 6 - 1;
        return (least + change, code - 3 - 6 * change);
    }
    if whole {
        return match code {
            ..197 => ((code + 2) / 3 + 19, 2 * (code - (code + 2) / 3 * 3 + 1)),
            _ => (code - 112, 0),
        };
    }
    let (before, range) = if rate == R795 { (10, 19) } else { (5, 9) };
    let least = (last - before).max(20).min(longest - range);
    if !matches!(rate, R475 | R515 | R590 | R670) {
        let change = (code + 2) / 3 - 1;
        return (least + change, 2 * (code - 2 - 3 * change));
    }
    // Only the middle of the range has thirds.
    let middle = last.min(least + 5).max(least + range - 4);
    match code {
        ..4 => (middle - 5 + code, 0),
        4..12 => {
            let change = (code - 2) / 3 - 2;
            (middle + change, 2 * (code - 9 - 3 * change))
        }
        _ => (middle + code - 11, 0),
    }
}

/// Makes the next part from what was `lag` samples and some sixths before.
fn repeat(sound: &mut [i16; OLD + PART], lag: usize, sixths: i16) {
    // The filter goes forward from the sample before.
    let (lag, sixths) =
        if sixths > 0 { (lag + 1, 6 - sixths as usize) } else { (lag, -sixths as usize) };
    for i in OLD..OLD + PART {
        let from = i - lag;
        let sum = (0..10).fold(0, |sum, j| {
            let sum = mac(sum, sound[from - j], BETWEEN[sixths + 6 * j]);
            mac(sum, sound[from + 1 + j], BETWEEN[6 - sixths + 6 * j])
        });
        sound[i] = round(sum);
    }
}

/// One side of the filter that gives the sound between samples.
#[rustfmt::skip]
const BETWEEN: [i16; 61] = [
    29443, 28346, 25207, 20449, 14701, 8693, 3143, -1352, -4402, -5865, -5850, -4673, -2783, -672,
    1211, 2536, 3130, 2991, 2259, 1170, 0, -1001, -1652, -1868, -1666, -1147, -464, 218, 756, 1060,
    1099, 904, 550, 135, -245, -514, -634, -602, -451, -231, 0, 191, 308, 340, 296, 198, 78, -36,
    -120, -163, -165, -132, -79, -19, 34, 73, 91, 89, 70, 38, 0,
];

/// Gives the sound the shape of the mouth. The memory is the end of the last output. Returns
/// whether a number was too large.
pub fn synthesize(
    filter: &[i16; FILTER],
    input: &[i16],
    output: &mut [i16],
    memory: &[i16; ORDER],
) -> bool {
    let mut too_loud = false;
    let mut limit = |value: i64| {
        let limited = value.clamp(i32::MIN.into(), i32::MAX.into());
        too_loud |= limited != value;
        limited
    };
    // The newest sample comes first.
    let mut last = *memory;
    last.reverse();
    for (output, &input) in output.iter_mut().zip(input) {
        let mut sum = limit(2 * i64::from(input) * i64::from(filter[0]));
        for (&factor, &sample) in filter[1..].iter().zip(&last) {
            let product = limit(2 * i64::from(factor) * i64::from(sample));
            sum = limit(sum - product);
        }
        let sum = limit(sum << 3);
        *output = (limit(sum + 0x8000) >> 16) as i16;
        last.rotate_right(1);
        last[0] = *output;
    }
    too_loud
}

/// Makes a part quieter that is louder than the last ones.
fn limit(part: &mut [i16; PART], loudness: i16, last: &[i16; 9], careful: bool) {
    let before = (last[7].saturating_add(last[8]) >> 1).min(last[8]);
    let usual = median(*last);
    if loudness >= usual || loudness <= 5 {
        return;
    }
    let most = before.saturating_mul(4);
    let most = if careful { most.saturating_sub(before) } else { most };
    let room = room16(loudness);
    let factor = wide(usual.min(most), div(16383, loudness << room));
    let factor = shift(factor, room - 20).min(0x7fff) as i16;
    for sample in part {
        *sample = (wide(factor, *sample) >> 11) as i16;
    }
}

/// Finds out whether there is only noise in the background.
#[derive(Clone, Debug)]
struct Background {
    /// The loudness of the last packets.
    loudness: [i16; 60],
    /// The packets that sounded like noise, up to 30.
    noisy: u8,
    /// The packets without a pitch, up to 10.
    unvoiced: u8,
}

impl Background {
    fn follow(&mut self, pitch_gains: &[i16; 9], samples: &[i16; PACKET]) {
        let loudness = match energy(samples) {
            0x2000_0000.. => i16::MAX,
            energy => (energy >> 14) as i16,
        };
        let max = |loudness: &[i16]| loudness.iter().copied().max().unwrap_or(0);
        let floor = self.loudness.iter().copied().min().unwrap_or(0).saturating_mul(16);
        let noisy = max(&self.loudness[..56]) > 20
            && (21..17578).contains(&loudness)
            && (loudness < floor || max(&self.loudness[40..]) < 1953);
        self.noisy = if noisy { (self.noisy + 1).min(30) } else { 0 };
        self.loudness.rotate_left(1);
        self.loudness[59] = loudness;

        let least = match self.noisy {
            16.. => 16383,
            9.. => 15565,
            _ => 13926,
        };
        let gain = if self.noisy > 20 {
            median(*pitch_gains)
        } else {
            median([4, 5, 6, 7, 8].map(|i| pitch_gains[i]))
        };
        self.unvoiced = if gain > least { 0 } else { (self.unvoiced + 1).min(10) };
    }
}

/// Keeps the gain of the pulses even while the filter does not change, as in noise.
#[derive(Clone, Debug)]
struct Steadiness {
    gains: [i16; 7],
    /// The parts with another filter than usual, one after the other.
    changed: i16,
    /// The parts since there were many of them.
    steady: i16,
}

impl Steadiness {
    fn mix(&mut self, gain: i16, lines: &Lines, mean: &Lines, help: bool, unvoiced: u8) -> i16 {
        self.gains.rotate_left(1);
        self.gains[6] = gain;
        let change = mean.iter().zip(lines).fold(0i16, |sum, (&mean, &line)| {
            let change = mean.saturating_sub(line).saturating_abs();
            let (room, mean_room) = (room16(change) - 1, room16(mean));
            let ratio = div(shift16(change, room), shift16(mean, mean_room));
            sum.saturating_add(shift16(ratio, mean_room - room - 2))
        });
        self.changed = if change > 5325 { self.changed.saturating_add(1) } else { 0 };
        if self.changed > 10 {
            self.steady = 0;
        }
        let over = change.wrapping_sub(if help && unvoiced > 1 { 4506 } else { 3277 }).max(0);
        // How much of the real gain stays: all of it is 8192.
        let real = if over > 2048 || self.steady < 40 || change > 5325 { 8192 } else { over * 4 };
        let (gains, share) = if help { (&self.gains[..], 4681) } else { (&self.gains[2..], 6554) };
        let usual = round(gains.iter().fold(0, |sum, &gain| mac(sum, share, gain)));
        self.steady = self.steady.saturating_add(1);
        let sum = mac(wide(real, gain), 8192, usual);
        round(shift(msu(sum, real, usual), 2))
    }
}
