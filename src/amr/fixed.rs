//! The arithmetic of AMR: whole numbers that stop at their limits instead of going over them.
//! Everybody has to do it in the same way, as small differences grow with time.

/// The product of two fractions with 15 bits.
pub fn mul(a: i16, b: i16) -> i16 {
    ((i32::from(a) * i32::from(b)) >> 15).min(0x7fff) as i16
}

/// The product of two fractions with 15 bits, as a fraction with 31 bits.
pub fn wide(a: i16, b: i16) -> i32 {
    (i32::from(a) * i32::from(b)).saturating_mul(2)
}

/// Adds a product.
pub fn mac(sum: i32, a: i16, b: i16) -> i32 {
    sum.saturating_add(wide(a, b))
}

/// Takes away a product.
pub fn msu(sum: i32, a: i16, b: i16) -> i32 {
    sum.saturating_sub(wide(a, b))
}

/// Shifts to the left, or to the right if the number is negative.
pub fn shift(value: i32, left: i32) -> i32 {
    if left < 0 {
        return value >> (-left).min(31);
    }
    let shifted = i64::from(value) << left.min(32);
    shifted.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

/// Shifts to the left, or to the right if the number is negative.
pub fn shift16(value: i16, left: i32) -> i16 {
    if left < 0 {
        return value >> (-left).min(15);
    }
    let shifted = i64::from(value) << left.min(16);
    shifted.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

/// Shifts to the right and rounds.
pub fn shift_round(value: i32, right: i32) -> i32 {
    match right {
        32.. => 0,
        1.. => (value >> right) + (value >> (right - 1) & 1),
        _ => shift(value, -right),
    }
}

/// The upper half, rounded.
pub fn round(value: i32) -> i16 {
    (value.saturating_add(0x8000) >> 16) as i16
}

/// How far a number can be shifted to the left.
pub fn room(value: i32) -> i32 {
    match value {
        0 => 0,
        value => (value ^ value >> 31).leading_zeros() as i32 - 1,
    }
}

/// How far a number can be shifted to the left.
pub fn room16(value: i16) -> i32 {
    match value {
        0 => 0,
        value => (value ^ value >> 15).leading_zeros() as i32 - 1,
    }
}

/// Divides positive numbers where the second one is not smaller.
pub fn div(a: i16, b: i16) -> i16 {
    if a <= 0 || a > b {
        0
    } else if a == b {
        i16::MAX
    } else {
        ((i32::from(a) << 15) / i32::from(b)) as i16
    }
}

/// Twice the sum of all squares.
pub fn energy(samples: &[i16]) -> i32 {
    samples.iter().fold(0, |sum, &x| mac(sum, x, x))
}

/// The product of a number in two parts (the upper 16 bits and the 15 bits below) and a fraction.
pub fn mul_parts(high: i16, low: i16, factor: i16) -> i32 {
    mac(wide(high, factor), mul(low, factor), 1)
}

/// The same for a number with both parts.
pub fn mul_long(value: i32, factor: i16) -> i32 {
    mul_parts((value >> 16) as i16, (value >> 1 & 0x7fff) as i16, factor)
}

/// The value between two entries of a table. The fraction has 15 bits.
pub fn between(table: &[i16], index: usize, fraction: i16) -> i32 {
    msu(i32::from(table[index]) << 16, table[index].wrapping_sub(table[index + 1]), fraction)
}

/// The logarithm to the base of two: its whole part and 15 bits of the fraction.
pub fn logarithm(value: i32) -> (i16, i16) {
    if value <= 0 {
        return (0, 0);
    }
    let room = room(value);
    let value = value << room >> 10;
    let fraction = between(&LOGARITHMS, (value >> 15) as usize - 32, (value & 0x7fff) as i16);
    (30 - room as i16, (fraction >> 16) as i16)
}

/// The way back from [`logarithm`].
pub fn power(whole: i16, fraction: i16) -> i32 {
    let value = wide(fraction, 32);
    let index = (value >> 16 & 31) as usize;
    shift_round(between(&POWERS, index, (value >> 1 & 0x7fff) as i16), 30 - i32::from(whole))
}

/// One divided by the square root of a fraction, which has to be as large as possible, and of a power
/// of two. Gives them in the same way.
pub fn inverse_root(fraction: i32, exponent: i32) -> (i32, i32) {
    if fraction <= 0 {
        return (i32::MAX, 0);
    }
    let value = fraction >> if exponent & 1 == 1 { 10 } else { 9 };
    let index = (value >> 16) as usize - 16;
    (between(&INVERSE_ROOTS, index, (value >> 1 & 0x7fff) as i16), -((exponent - 1) >> 1))
}

/// For one divided by the square root.
#[rustfmt::skip]
const INVERSE_ROOTS: [i16; 49] = [
    32767, 31790, 30894, 30070, 29309, 28602, 27945, 27330, 26755, 26214, 25705, 25225, 24770,
    24339, 23930, 23541, 23170, 22817, 22479, 22155, 21845, 21548, 21263, 20988, 20724, 20470,
    20225, 19988, 19760, 19539, 19326, 19119, 18919, 18725, 18536, 18354, 18176, 18004, 17837,
    17674, 17515, 17361, 17211, 17064, 16921, 16782, 16646, 16514, 16384,
];

/// For logarithms.
#[rustfmt::skip]
const LOGARITHMS: [i16; 33] = [
    0, 1455, 2866, 4236, 5568, 6863, 8124, 9352, 10549, 11716, 12855, 13967, 15054, 16117, 17156,
    18172, 19167, 20142, 21097, 22033, 22951, 23852, 24735, 25603, 26455, 27291, 28113, 28922,
    29716, 30497, 31266, 32023, 32767,
];

/// For powers of two.
#[rustfmt::skip]
const POWERS: [i16; 33] = [
    16384, 16743, 17109, 17484, 17867, 18258, 18658, 19066, 19484, 19911, 20347, 20792, 21247,
    21713, 22188, 22674, 23170, 23678, 24196, 24726, 25268, 25821, 26386, 26964, 27554, 28158,
    28774, 29405, 30048, 30706, 31379, 32066, 32767,
];
