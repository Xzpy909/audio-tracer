//! A filter that makes sounds clearer that repeat themselves, such as voices.

use super::bits::Bits;
use super::tables::{NOW, THEN};
use super::Kind;

/// What a packet has about the repetition.
pub struct Repetition {
    active: bool,
    code: usize,
}

impl Repetition {
    pub fn read(bits: &mut Bits) -> Self {
        Repetition { active: bits.flag(), code: bits.number(9) }
    }
}

/// The filter of one packet.
#[derive(Clone, Debug)]
struct Filter {
    /// In quarters of a sample.
    lag: usize,
    now: Vec<f32>,
    then: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct Repeater {
    filter: Option<Filter>,
    /// The last samples after the filter.
    past: Vec<f32>,
    /// The last samples before the filter.
    input: Vec<f32>,
}

/// How strong the filter is.
#[derive(Clone, Copy)]
enum Fade {
    In,
    Out,
    No,
}

impl Repeater {
    pub fn new(kind: Kind) -> Self {
        // The longest lag, and the samples around it
        let past = kind.samples_of(10_000) * 912 / 512 + 8;
        Repeater { filter: None, past: vec![0.0; past], input: vec![0.0; 11] }
    }

    /// Filters the sound of a packet with this many bytes.
    pub fn apply(
        &mut self,
        kind: Kind,
        repetition: Option<&Repetition>,
        bytes: usize,
        sound: &mut [f32],
    ) {
        let new = repetition.and_then(|repetition| Filter::new(kind, repetition, bytes));
        let old = std::mem::replace(&mut self.filter, new);
        let new = self.filter.as_ref();
        // The filter only changes in the first part
        let first = kind.samples_of(2_500);
        let memory = self.input.len();
        let mut input = self.input.clone();
        input.extend_from_slice(sound);
        self.input.copy_from_slice(&input[input.len() - memory..]);

        let start = self.past.len();
        let mut output = std::mem::take(&mut self.past);
        output.extend_from_slice(sound);
        let end = start + first;
        match (&old, new) {
            (None, None) => {}
            (None, Some(new)) => new.run(&input, &mut output, start..end, Fade::In),
            (Some(old), None) => old.run(&input, &mut output, start..end, Fade::Out),
            (Some(old), Some(new)) if old.lag == new.lag => {
                new.run(&input, &mut output, start..end, Fade::No);
            }
            (Some(old), Some(new)) => {
                old.run(&input, &mut output, start..end, Fade::Out);
                let again = output[start - memory..].to_vec();
                new.run(&again, &mut output, start..end, Fade::In);
            }
        }
        if let Some(new) = new {
            let rest = end..output.len();
            new.run(&input[first..], &mut output, rest, Fade::No);
        }
        sound.copy_from_slice(&output[start..]);
        self.past = output.split_off(output.len() - start);
    }
}

impl Filter {
    fn new(kind: Kind, repetition: &Repetition, bytes: usize) -> Option<Self> {
        let mut bits = bytes * 8 * 4 / (1 + kind.length);
        match kind.length {
            0 => bits = (6 * bits + 5) / 10,
            1 => bits = bits.saturating_sub(160),
            _ => {}
        }
        let strength = (bits / 80).saturating_sub(3 + kind.rate);
        if !repetition.active || strength > 3 {
            return None;
        }
        let code = repetition.code;
        let lag = match code {
            440.. => 4 * (code - 283),
            380.. => 2 * (code - 126),
            _ => code + 128,
        };
        let lag = (lag * kind.samples_of(10_000) + 64) / 128;
        let gain = 0.4 - 0.05 * strength as f32;
        let now = NOW[kind.rate][strength].iter().map(|factor| 0.85 * gain * factor).collect();
        let then = THEN[kind.rate][lag % 4].iter().map(|factor| gain * factor).collect();
        Some(Filter { lag, now, then })
    }

    /// The input has some more samples before the range of the output.
    fn run(&self, input: &[f32], output: &mut [f32], range: std::ops::Range<usize>, fade: Fade) {
        let size = self.now.len();
        let memory = 11;
        let (start, count) = (range.start, range.len() as f32);
        for i in range {
            let now = &input[i - start + memory + 1 - size..=i - start + memory];
            let newest = i - self.lag / 4 + size / 2 - 1;
            let then = &output[newest + 1 - size..=newest];
            let sum = |factors: &[f32], samples: &[f32]| -> f32 {
                factors.iter().zip(samples.iter().rev()).map(|(a, b)| a * b).sum()
            };
            let change = sum(&self.now, now) - sum(&self.then, then);
            let strength = match fade {
                Fade::In => (i - start) as f32 / count,
                Fade::Out => 1.0 - (i - start) as f32 / count,
                Fade::No => 1.0,
            };
            output[i] = now[size - 1] - strength * change;
        }
    }
}
