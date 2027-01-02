//! The numbers that a frame can be decoded with.
//!
//! Lossless DTS adds the difference to a normal frame, so that frame has to be decoded with whole
//! numbers, and each step has to round in the same way as in the encoder. Everything else uses
//! floating point.

/// A sample. Full loudness is 1 in floating point, and 2^23 in whole numbers.
pub(super) trait Number: Copy + Default {
    /// What the codes of samples have to be multiplied with.
    type Scale: Copy;

    /// `step` and `factor` are in steps of 1/2^22, and `scale` is in steps of a sample.
    fn scale(step: u32, factor: u32, scale: u32) -> Self::Scale;
    fn scaled(code: i32, scale: Self::Scale) -> Self;
    /// Gives a sample of a high band, which has steps of 1/16.
    fn from_high(sample: i8, scale: u32) -> Self;
    /// Gives a sample for low frequencies.
    fn from_low(sample: i32, scale: u32) -> Self;
    /// Adds what is expected from the last samples. The factors are in steps of 1/8192.
    fn predicted(self, last: &[Self; 4], factors: &[i16; 4]) -> Self;
    /// Gives a sample for another channel. The scale is in steps of 1/131072.
    fn joined(self, scale: i32) -> Self;
    /// Adds a sample.
    fn plus(self, other: Self) -> Self;
    /// Multiplies with a factor.
    fn times(self, factor: f64) -> Self;
    /// Gives the sum and the difference.
    fn sum_and_difference(self, other: Self) -> (Self, Self);
    /// Removes a sample that was mixed into this one, 3 dB more quiet.
    fn without(self, other: Self) -> Self;
}

/// Full loudness in whole numbers.
pub(super) const FULL: f32 = (1 << 23) as f32;

impl Number for f32 {
    type Scale = f32;

    fn scale(step: u32, factor: u32, scale: u32) -> f32 {
        let unit = (1 << 22) as f32;
        step as f32 / unit * (factor as f32 / unit) * (scale as f32 / FULL)
    }

    #[inline]
    fn scaled(code: i32, scale: f32) -> f32 {
        code as f32 * scale
    }

    #[inline]
    fn from_high(sample: i8, scale: u32) -> f32 {
        f32::from(sample) * (scale as f32 / FULL / 16.0)
    }

    fn from_low(sample: i32, scale: u32) -> f32 {
        sample as f32 * (scale as f32 * 0.035 / FULL)
    }

    #[inline]
    fn predicted(self, last: &[f32; 4], factors: &[i16; 4]) -> f32 {
        let products = last.iter().zip(factors).map(|(last, &factor)| last * f32::from(factor));
        self + products.sum::<f32>() / 8192.0
    }

    #[inline]
    fn joined(self, scale: i32) -> f32 {
        self * (scale as f32 / 131072.0)
    }

    #[inline]
    fn plus(self, other: f32) -> f32 {
        self + other
    }

    #[inline]
    fn times(self, factor: f64) -> f32 {
        self * factor as f32
    }

    #[inline]
    fn sum_and_difference(self, other: f32) -> (f32, f32) {
        (self + other, self - other)
    }

    #[inline]
    fn without(self, other: f32) -> f32 {
        self - other * std::f32::consts::FRAC_1_SQRT_2
    }
}

impl Number for i32 {
    /// A factor, and how many of its bits are after the point.
    type Scale = (i64, u32);

    fn scale(step: u32, factor: u32, scale: u32) -> (i64, u32) {
        let scale = limit(shift_round(i64::from(factor) * i64::from(scale), 22));
        let scale = i64::from(step) * i64::from(scale);
        // Only 23 bits are used.
        let extra = (64 - (scale >> 23).leading_zeros()).min(22);
        (scale >> extra, 22 - extra)
    }

    #[inline]
    fn scaled(code: i32, (scale, bits): (i64, u32)) -> i32 {
        limit(shift_round(i64::from(code) * scale, bits))
    }

    #[inline]
    fn from_high(sample: i8, scale: u32) -> i32 {
        limit(shift_round(i64::from(sample) * i64::from(scale), 4))
    }

    fn from_low(sample: i32, scale: u32) -> i32 {
        // 0.035
        let scale = shift_round(4_697_620 * i64::from(scale), 23);
        limit((i64::from(sample) * scale) >> 4)
    }

    #[inline]
    fn predicted(self, last: &[i32; 4], factors: &[i16; 4]) -> i32 {
        let products = last.iter().zip(factors).map(|(&a, &b)| i64::from(a) * i64::from(b));
        limit(i64::from(self) + i64::from(limit(shift_round(products.sum(), 13))))
    }

    #[inline]
    fn joined(self, scale: i32) -> i32 {
        limit(shift_round(i64::from(self) * i64::from(scale), 17))
    }

    #[inline]
    fn plus(self, other: i32) -> i32 {
        limit(i64::from(self) + i64::from(other))
    }

    #[inline]
    fn times(self, factor: f64) -> i32 {
        limit((f64::from(self) * factor).round() as i64)
    }

    #[inline]
    fn sum_and_difference(self, other: i32) -> (i32, i32) {
        (limit(i64::from(self) + i64::from(other)), limit(i64::from(self) - i64::from(other)))
    }

    #[inline]
    fn without(self, other: i32) -> i32 {
        // The square root of 1/2 in steps of 1/2^23
        limit(i64::from(self) - shift_round(5_931_520 * i64::from(other), 23))
    }
}

/// Removes this many bits after the point.
#[inline]
pub(super) fn shift_round(value: i64, bits: u32) -> i64 {
    (value + (1 << bits >> 1)) >> bits
}

/// Limits a sample to 24 bits.
#[inline]
pub(super) fn limit(value: i64) -> i32 {
    value.clamp(-(1 << 23), (1 << 23) - 1) as i32
}
