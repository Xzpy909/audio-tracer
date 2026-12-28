//! The height channels of DTS:X, which come after the lossless sound for 7.1 channels.
//!
//! There is no public description of this. It is known from streams: the part starts with its own
//! header, and then there is a set of channels like the others.

use super::mix::{from_decibels, multiply};
use super::samples::Codes;
use super::sets::{Header, DAMAGED};
use super::{Output, Sound};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::Speaker;

const SYNC: [u8; 4] = [0x02, 0x00, 0x08, 0x50];

/// The channels: which bit says that it is mixed into the speaker below it, and which one that is.
const HEIGHTS: [(u32, Speaker, Speaker); 4] = [
    (0x02, Speaker::TopFrontLeft, Speaker::FrontLeft),
    (0x04, Speaker::TopFrontRight, Speaker::FrontRight),
    (0x10, Speaker::TopBackLeft, Speaker::BackLeft),
    (0x20, Speaker::TopBackRight, Speaker::BackRight),
];

const OTHER: DecodeError = DecodeError::Unsupported("DTS:X with other channels or objects");

/// Reads the height channels and takes them out of the others. `data` starts where the other
/// channels end. With an error, nothing is changed.
pub(super) fn add_heights(data: &[u8], header: &Header, output: &mut Output) -> Result<()> {
    if !data.starts_with(&SYNC) {
        return Err(OTHER);
    }
    let size = BitReader::new(&data[4..]).size(7)? + 1;
    let start = data.get(..size).filter(|_| size > 4 + 7 + 2).ok_or(DAMAGED)?;
    check(start)?;
    let mut bits = BitReader::new(&start[size - 7 - 2..]);
    let mut factors = [0; 4];
    for (factor, (bit, ..)) in factors.iter_mut().zip(HEIGHTS) {
        if bits.bits(8)? != bit {
            return Err(OTHER);
        }
        *factor = read_factor(bits.bits(6)?)?;
    }

    // There is a byte before the set that is not known.
    let data = data.get(size + 1..).ok_or(DAMAGED)?;
    let mut bits = BitReader::new(data);
    let size = bits.size(10)? + 1;
    check(data.get(..size).ok_or(DAMAGED)?)?;
    let set = header.read_set(&mut bits, 0, false)?;
    let rate = output.sample_rate;
    if set.channels != 4 || set.bands.len() != 1 || set.sample_rate != rate {
        return Err(OTHER);
    }
    if set.is_difference.contains(&true) {
        return Err(DAMAGED);
    }
    let data = &data[size..];
    let mut bits = BitReader::new(data);
    let sizes = header.read_sizes(&mut bits, std::slice::from_ref(&set))?;
    let (sizes_data, mut data) = data.split_at(bits.position() / 8);
    check(sizes_data)?;

    let samples = header.samples();
    let mut sound = Sound::new(&set, samples);
    let mut codes = Codes::default();
    for (segment, size) in sizes.into_iter().enumerate() {
        let (part, rest) = data.split_at_checked(size).ok_or(DAMAGED)?;
        data = rest;
        let start = segment << header.segment_bits;
        codes.read(part, &set, 0, start, header.segment_bits, &mut sound)?;
    }
    let Sound { mut bands, low_bits, .. } = sound;
    set.bands[0].predict(&mut bands[0]);
    set.bands[0].add_low_bits(&mut bands[0], &low_bits[0]);

    let mut places = [0; 4];
    for (place, (_, _, below)) in places.iter_mut().zip(HEIGHTS) {
        *place = output.speakers.iter().position(|&speaker| speaker == below).ok_or(OTHER)?;
    }
    let limit = |sample: i32| sample.clamp(-(1 << 23), (1 << 23) - 1);
    let shift = 24 - set.depth;
    for (i, mut samples) in std::mem::take(&mut bands[0]).into_iter().enumerate() {
        let below = &mut output.samples[places[i]];
        for (sample, below) in samples.iter_mut().zip(below) {
            *sample = limit(sample.wrapping_shl(shift));
            *below = limit(*below - multiply(*sample, factors[i], 15));
        }
        output.speakers.push(HEIGHTS[i].1);
        output.samples.push(samples);
    }
    Ok(())
}

/// How loud a height channel is in the one below it, in steps of 1/32768.
///
/// The codes are for steps of 0.5 dB up to 0 dB. All known streams have the one for -3 dB.
fn read_factor(code: u32) -> Result<i32> {
    match code {
        0 => Ok(0),
        // Lower ones have larger steps.
        31..=61 => {
            let decibels = f64::from(code as i32 - 61) / 2.0;
            Ok((32768.0 * from_decibels(decibels)).round() as i32)
        }
        _ => Err(OTHER),
    }
}

/// Checks bytes with a checksum in the last two.
fn check(data: &[u8]) -> Result<()> {
    if checksum(data) == 0 {
        Ok(())
    } else {
        Err(DAMAGED)
    }
}

fn checksum(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = crc << 1 ^ if crc >> 15 == 1 { 0x1021 } else { 0 };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use Speaker::*;

    const SAMPLES: usize = 32;

    /// Writes numbers with some bits.
    #[derive(Default)]
    struct Writer(Vec<bool>);

    impl Writer {
        fn add(&mut self, bits: u32, value: u32) {
            self.0.extend((0..bits).rev().map(|i| value >> i & 1 == 1));
        }

        fn bytes(&self) -> Vec<u8> {
            let bytes = self.0.chunks(8).map(|bits| {
                bits.iter().enumerate().fold(0, |byte, (i, &bit)| byte | u8::from(bit) << (7 - i))
            });
            bytes.collect()
        }
    }

    fn with_checksum(mut data: Vec<u8>) -> Vec<u8> {
        let crc = checksum(&data);
        data.extend(crc.to_be_bytes());
        data
    }

    /// The header of a lossless frame with two segments of 16 samples, and sizes with 12 bits.
    fn header() -> Header {
        let mut bits = Writer::default();
        for (count, value) in [(32, 0x41a2_9547), (4, 0), (8, 13), (5, 15), (16, 4000), (4, 1)] {
            bits.add(count, value);
        }
        for (count, value) in [(4, 1), (4, 4), (5, 11), (2, 0), (1, 1), (5, 10), (4, 0)] {
            bits.add(count, value);
        }
        bits.add(32, 0);
        Header::read(&bits.bytes()).unwrap()
    }

    /// A made-up sound for each height channel.
    fn sound(channel: usize, i: usize) -> i32 {
        [i as i32 * 1000, -300_000, (i as i32 - 9).pow(3), if i & 1 == 0 { 77 } else { -78 }]
            [channel]
    }

    /// Writes a part with these channels. The masks say what they are mixed into.
    fn part(masks: [u32; 4], gain: u32) -> Vec<u8> {
        let mut start = Writer::default();
        start.add(32, 0x0200_0850);
        start.add(7, 20);
        start.add(25, 0x123_4567);
        start.add(32, 0x89ab_cdef);
        for mask in masks {
            start.add(8, mask);
            start.add(6, gain);
        }
        let mut data = with_checksum(start.bytes());
        data.push(2);

        let mut set = Writer::default();
        // 4 channels with 24 bits and 48 kHz, whose samples are the difference to the last one
        for (count, value) in [(10, 20), (4, 3), (4, 15), (5, 23), (5, 23), (4, 12), (5, 0), (1, 0)]
        {
            set.add(count, value);
        }
        set.add(16, 0);
        set.add(8, 0b0101_0101);
        set.add(12, 0);
        set.add(32, 0);
        let mut set = set.bytes();
        set.resize(19, 0);
        data.extend(with_checksum(set));

        let mut segments = Vec::new();
        for segment in 0..2 {
            let mut bits = Writer::default();
            if segment == 0 {
                // One code for all channels, with 24 bits
                bits.add(2, 0b10);
                bits.add(5, 0);
                bits.add(5, 23);
            } else {
                bits.add(1, 1);
            }
            for channel in 0..4 {
                for i in 16 * segment..16 * (segment + 1) {
                    let last = if i > 0 { sound(channel, i - 1) } else { 0 };
                    let step = sound(channel, i) - last;
                    bits.add(24, (step << 1 ^ step >> 31) as u32);
                }
            }
            segments.push(bits.bytes());
        }
        let mut sizes = Writer::default();
        segments.iter().for_each(|segment| sizes.add(12, segment.len() as u32 - 1));
        data.extend(with_checksum(sizes.bytes()));
        data.extend(segments.concat());
        data
    }

    fn channels() -> Output {
        let speakers = vec![FrontCenter, FrontLeft, FrontRight, LowFrequency, BackLeft, BackRight];
        let samples = (0..6).map(|i| vec![100_000 * i; SAMPLES]).collect();
        Output { sample_rate: 48000, speakers, samples }
    }

    #[test]
    fn heights_are_taken_out_of_the_channels_below() {
        let mut output = channels();
        add_heights(&part([2, 4, 16, 32], 55), &header(), &mut output).unwrap();
        let heights = [TopFrontLeft, TopFrontRight, TopBackLeft, TopBackRight];
        assert_eq!(output.speakers[6..], heights);
        let before = channels();
        for (channel, below) in [1, 2, 4, 5].into_iter().enumerate() {
            for i in 0..SAMPLES {
                let height = sound(channel, i);
                assert_eq!(output.samples[6 + channel][i], height);
                let rest = f64::from(before.samples[below][i]) - f64::from(height) * 0.5f64.sqrt();
                assert!((f64::from(output.samples[below][i]) - rest).abs() < 6.0);
            }
        }
        assert_eq!(output.samples[0], before.samples[0]);
        assert_eq!(output.samples[3], before.samples[3]);
    }

    #[test]
    fn other_parts_change_nothing() {
        let good = part([2, 4, 16, 32], 55);
        let mut wrong = vec![part([2, 4, 16, 8], 55), part([2, 4, 16, 32], 7), Vec::new()];
        for i in 0..good.len() {
            wrong.push(good[..i].to_vec());
        }
        // The checksums find each damage before the samples, but for one byte without a known use.
        for i in (0..48).filter(|&i| i != 21) {
            for bit in 0..8 {
                let mut data = good.clone();
                data[i] ^= 1 << bit;
                wrong.push(data);
            }
        }
        for data in wrong {
            let mut output = channels();
            assert!(add_heights(&data, &header(), &mut output).is_err());
            assert_eq!(output.samples, channels().samples);
            assert_eq!(output.speakers, channels().speakers);
        }
    }

    #[test]
    fn damage_with_right_checksums_does_not_panic() {
        let good = part([2, 4, 16, 32], 55);
        let mut random = 1u32;
        for _ in 0..20_000 {
            let mut data = good.clone();
            for _ in 0..3 {
                random = random.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
                let place = 22 + (random >> 16) as usize % (data.len() - 22);
                data[place] ^= 1 << (random >> 8 & 7);
            }
            for (start, end) in [(22, 43), (43, 48)] {
                let crc = checksum(&data[start..end - 2]);
                data[end - 2..end].copy_from_slice(&crc.to_be_bytes());
            }
            let _ = add_heights(&data, &header(), &mut channels());
        }
    }
}
