//! What only Vorbis needs to read numbers.

pub(super) use crate::low_bits::BitReader;

use crate::error::Result;

/// Reads a number in the floating point format of Vorbis.
pub(super) fn read_float(bits: &mut BitReader) -> Result<f32> {
    let bits = bits.bits(32)?;
    let mantissa = f64::from(bits & 0x1f_ffff) * if bits >> 31 == 1 { -1.0 } else { 1.0 };
    let exponent = (bits >> 21 & 0x3ff) as i32 - 788;
    Ok((mantissa * 2f64.powi(exponent)) as f32)
}

/// How many bits a number has.
pub(super) fn length(number: usize) -> u32 {
    usize::BITS - number.leading_zeros()
}
