//! Reads the samples of the bands of a frame.

use super::header::Header;
use crate::bits::BitReader;
use crate::error::Result;

/// How many bands there are.
pub(super) const BANDS: usize = 32;

/// How many samples each band has in a frame.
pub(super) const BAND_SAMPLES: usize = 36;

/// The samples of a channel. The first index is the time.
pub(super) type Bands = [[f32; BANDS]; BAND_SAMPLES];

/// How many different values the samples of a band can have, for each number that a frame can
/// give. There are 4, 8 or 16 of them.
type Steps = &'static [u32];

const HIGH_4: Steps =
    &[0, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535];
const MIDDLE_4: Steps = &[0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65535];
const HIGH_3: Steps = &[0, 3, 5, 7, 9, 15, 31, 65535];
const HIGH_2: Steps = &[0, 3, 5, 65535];
const LOW_4: Steps = &[0, 3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767];
const LOW_3: Steps = &[0, 3, 5, 9, 15, 31, 63, 127];
const LOW_RATE_4: Steps =
    &[0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383];
const LOW_RATE_2: Steps = &[0, 3, 5, 9];

/// The steps for each group of bands, with the band after its last one.
fn steps(header: &Header) -> &'static [(usize, Steps)] {
    let bitrate = header.bitrate / header.channels;
    match header.sample_rate {
        _ if header.is_low_rate => &[(4, LOW_RATE_4), (11, LOW_3), (30, LOW_RATE_2)],
        32000 if bitrate < 56 => &[(2, LOW_4), (12, LOW_3)],
        _ if bitrate < 56 => &[(2, LOW_4), (8, LOW_3)],
        32000 | 44100 if bitrate > 80 => &[(3, HIGH_4), (11, MIDDLE_4), (23, HIGH_3), (30, HIGH_2)],
        _ => &[(3, HIGH_4), (11, MIDDLE_4), (23, HIGH_3), (27, HIGH_2)],
    }
}

/// What a frame says about a band of a channel.
#[derive(Clone, Copy, Default)]
struct Band {
    /// 0 if there are no samples.
    steps: u32,
    /// How loud each third of the frame is.
    scales: [f32; 3],
}

/// Reads all channels. The bits are after the header.
pub(super) fn read_bands(header: &Header, bits: &mut BitReader) -> Result<Vec<Bands>> {
    if header.has_check {
        bits.skip(16)?;
    }
    let channels = header.channels;
    let mut bands = [[Band::default(); 2]; BANDS];
    let mut count = 0;
    for &(end, steps) in steps(header) {
        for (i, band) in bands.iter_mut().enumerate().take(end).skip(count) {
            for channel in 0..channels {
                band[channel].steps = if channel == 1 && i >= header.joint_start {
                    band[0].steps
                } else {
                    steps[bits.size(steps.len().ilog2())?]
                };
            }
        }
        count = end;
    }
    let bands = &mut bands[..count];

    // Which thirds of the frame have the same scale as the one before
    let mut shared = [[0; 2]; BANDS];
    for (band, shared) in bands.iter().zip(&mut shared) {
        for (band, shared) in band.iter().zip(shared) {
            if band.steps > 0 {
                *shared = bits.bits(2)?;
            }
        }
    }
    for (band, shared) in bands.iter_mut().zip(shared) {
        for (band, shared) in band.iter_mut().zip(shared) {
            if band.steps > 0 {
                let mut scale = || Ok(2f32.powf(1.0 - bits.bits(6)? as f32 / 3.0));
                let first = scale()?;
                let second = if matches!(shared, 0 | 3) { scale()? } else { first };
                let third = if matches!(shared, 0 | 1) { scale()? } else { second };
                band.scales = [first, second, third];
            }
        }
    }

    let mut output = vec![[[0.0; BANDS]; BAND_SAMPLES]; channels];
    for start in (0..BAND_SAMPLES).step_by(3) {
        for (i, band) in bands.iter().enumerate() {
            let mut samples = [0.0; 3];
            for (channel, (band, output)) in band.iter().zip(&mut output).enumerate() {
                if band.steps == 0 {
                    continue;
                }
                if channel == 0 || i < header.joint_start {
                    samples = read_samples(bits, band.steps)?;
                }
                let scale = band.scales[start / 12];
                for (output, sample) in output[start..start + 3].iter_mut().zip(samples) {
                    output[i] = sample * scale;
                }
            }
        }
    }
    Ok(output)
}

/// Reads three samples from -1 to 1.
#[inline]
fn read_samples(bits: &mut BitReader, steps: u32) -> Result<[f32; 3]> {
    let numbers = match steps {
        // Three samples are in one number.
        3 | 5 | 9 => {
            let number = bits.bits((steps * steps * steps).ilog2() + 1)?;
            [number % steps, number / steps % steps, number / steps / steps % steps]
        }
        _ => {
            let size = steps.ilog2() + 1;
            [bits.bits(size)?, bits.bits(size)?, bits.bits(size)?]
        }
    };
    let factor = 1.0 / steps as f32;
    Ok(numbers.map(|number| (2 * number as i32 + 1 - steps as i32) as f32 * factor))
}
