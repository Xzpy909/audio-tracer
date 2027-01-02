//! G.726, the ADPCM of telephones. Files call it G.721 if it has 4 bits for a sample, and G.723 if it
//! has 3 or 5.
//!
//! Many small numbers in here are floating point numbers of their own kind: 6 bits for
//! the value, 4 for the exponent, and a sign.

/// What is known from the samples before.
#[derive(Clone, Debug)]
pub(crate) struct State {
    /// How fast the size of the steps follows, and the size itself: once as it was lately, and once
    /// over a longer time with 6 more bits.
    speed: i32,
    fast: i32,
    slow: i32,
    /// The mean of how much the codes differ, over a short and a long time.
    short_mean: i32,
    long_mean: i32,
    /// The factors for the last two samples, and for the last six differences.
    a: [i32; 2],
    b: [i32; 6],
    samples: [i32; 2],
    differences: [i32; 6],
    /// Whether the last two sums were negative.
    signs: [bool; 2],
    is_tone: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            speed: 0,
            fast: 544,
            slow: 34816,
            short_mean: 0,
            long_mean: 0,
            a: [0; 2],
            b: [0; 6],
            samples: [32; 2],
            differences: [32; 6],
            signs: [false; 2],
            is_tone: false,
        }
    }
}

/// What the codes of one size mean. The second half of them is the first one backwards, and negative.
struct Codes {
    /// The logarithm of the difference.
    sizes: &'static [i32],
    /// How the size of the steps changes.
    growth: &'static [i32],
    /// What the code adds to the mean.
    weights: &'static [i32],
}

const CODES: [Codes; 4] = [
    Codes { sizes: &[116, 365], growth: &[-704, 14048], weights: &[0, 0xe00] },
    Codes {
        sizes: &[-2048, 135, 273, 373],
        growth: &[-128, 960, 4384, 18624],
        weights: &[0, 0x200, 0x400, 0xe00],
    },
    Codes {
        sizes: &[-2048, 4, 135, 213, 273, 323, 373, 425],
        growth: &[-384, 576, 1312, 2048, 3584, 6336, 11360, 35904],
        weights: &[0, 0, 0, 0x200, 0x200, 0x200, 0x600, 0xe00],
    },
    Codes {
        sizes: &[-2048, -66, 28, 104, 169, 224, 274, 318, 358, 395, 429, 459, 488, 514, 539, 566],
        growth: &[
            448, 448, 768, 1248, 1280, 1312, 1856, 3200, 4512, 5728, 7008, 8960, 11456, 14080,
            16928, 22272,
        ],
        weights: &[
            0, 0, 0, 0, 0, 0x200, 0x200, 0x200, 0x200, 0x200, 0x400, 0x600, 0x800, 0xa00, 0xc00,
            0xc00,
        ],
    },
];

/// How many bits a number has.
fn size(number: i32) -> i32 {
    32 - number.leading_zeros() as i32
}

/// Turns a number into a small floating point number.
fn to_small(number: i32, is_negative: bool) -> i32 {
    let exponent = size(number);
    let mantissa = if number == 0 { 32 } else { (number << 6) >> exponent };
    let small = (exponent << 6) + mantissa;
    if is_negative {
        small - 0x400
    } else {
        small
    }
}

/// Multiplies a factor with a small floating point number.
fn multiply(factor: i32, small: i32) -> i32 {
    let size_of = if factor > 0 { factor } else { -factor & 0x1fff };
    let exponent = size(size_of) - 6;
    let mantissa = match size_of {
        0 => 32,
        _ if exponent >= 0 => size_of >> exponent,
        _ => size_of << -exponent,
    };
    let exponent = exponent + (small >> 6 & 15) - 13;
    let product = (mantissa * (small & 63) + 0x30) >> 4;
    let product = if exponent >= 0 { (product << exponent) & 0x7fff } else { product >> -exponent };
    if (factor ^ small) < 0 {
        -product
    } else {
        product
    }
}

impl State {
    /// Decodes a code with 2 to 5 bits.
    pub fn next(&mut self, code: u8, bits: u32) -> i32 {
        let codes = &CODES[bits as usize - 2];
        let (code, half) = (usize::from(code), codes.sizes.len());
        let is_negative = code >= half;
        let place = if is_negative { 2 * half - 1 - code } else { code };

        // The standard has only 16 bits here. Sound that is not damaged fits into them.
        let wrap = |number: i32| i32::from(number as i16);
        let product = |(factor, small): (&i32, &i32)| multiply(factor >> 2, *small);
        let from_differences = wrap(self.b.iter().zip(&self.differences).map(product).sum());
        let from_samples: i32 = self.a.iter().zip(&self.samples).map(product).sum();
        let prediction = wrap(from_differences + from_samples) >> 1;

        let step = self.step();
        let log = codes.sizes[place] + (step >> 2);
        let difference = match log {
            ..0 => 0,
            _ => ((128 + (log & 127)) << 7) >> (14 - (log >> 7 & 15)),
        };
        let signed = if is_negative { -difference } else { difference };
        let sample = wrap(prediction + signed);
        let sum = wrap(signed + (from_differences >> 1));

        // After a tone, a large difference is a new signal, and all starts from the beginning.
        let exponent = self.slow >> 15;
        let limit = if exponent > 9 { 31 << 10 } else { (32 + (self.slow >> 10 & 31)) << exponent };
        let is_new = self.is_tone && difference > (limit + (limit >> 1)) >> 1;
        let signs = self.signs;
        self.signs = [sum < 0, signs[0]];
        if is_new {
            self.a = [0; 2];
            self.b = [0; 6];
        } else {
            self.change_poles(signs, sum);
            self.change_zeros(bits, difference, is_negative);
        }
        self.is_tone = self.a[1] < -11776;
        self.follow(step, codes.growth[place], codes.weights[place]);
        if is_new {
            self.speed = 256;
        }

        self.differences.rotate_right(1);
        self.differences[0] = to_small(difference, is_negative);
        self.samples = [to_small(sample.abs() & 0x7fff, sample < 0), self.samples[0]];
        sample.clamp(-0x2000, 0x1fff) << 2
    }

    /// The logarithm of the size of the next step.
    fn step(&self) -> i32 {
        if self.speed >= 256 {
            return self.fast;
        }
        let slow = self.slow >> 6;
        let change = (self.fast - slow) * (self.speed >> 2);
        slow + if change < 0 { (change + 63) >> 6 } else { change >> 6 }
    }

    /// Follows the loudness.
    fn follow(&mut self, step: i32, growth: i32, weight: i32) {
        self.fast = (step + ((growth - step) >> 5)).clamp(544, 5120);
        self.slow += self.fast + (-self.slow >> 6);
        self.short_mean += (weight - self.short_mean) >> 5;
        self.long_mean += ((weight << 2) - self.long_mean) >> 7;
        let changes = ((self.short_mean << 2) - self.long_mean).abs() >= self.long_mean >> 3;
        let goal = if step < 1536 || self.is_tone || changes { 0x200 } else { 0 };
        self.speed += (goal - self.speed) >> 4;
    }

    /// Changes the factors for the last two samples.
    fn change_poles(&mut self, signs: [bool; 2], sum: i32) {
        let [a1, a2] = self.a;
        let mut second = a2 - (a2 >> 7);
        if sum != 0 {
            let is_same = signs[0] == self.signs[0];
            let part = if is_same { -a1 } else { a1 };
            // The direction counts for the value, and the sign before the last one for the limits.
            second += match part {
                ..-8191 => -0x100,
                8192.. => 0xff,
                _ => part >> 5,
            };
            second += if signs[1] == self.signs[0] { 0x80 } else { -0x80 };
            second = second.clamp(-12288, 12288);
        }
        let mut first = a1 - (a1 >> 8);
        if sum != 0 {
            first += if signs[0] == self.signs[0] { 192 } else { -192 };
        }
        let limit = 15360 - second;
        self.a = [first.clamp(-limit, limit), second];
    }

    /// Changes the factors for the last differences.
    fn change_zeros(&mut self, bits: u32, difference: i32, is_negative: bool) {
        for (b, before) in self.b.iter_mut().zip(self.differences) {
            *b -= *b >> if bits == 5 { 9 } else { 8 };
            if difference != 0 {
                *b += if is_negative == (before < 0) { 128 } else { -128 };
            }
            *b = i32::from(*b as i16);
        }
    }
}
