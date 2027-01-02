//! The lines, which are how strong each frequency is.

use super::bits::Bits;
use super::tables::{LINES, STATES};
use super::{Kind, Result, DAMAGED};

/// What comes before the lines.
pub struct Header {
    /// How many lines are stored.
    count: usize,
    /// Whether the lowest bits of large lines come at the end.
    low_bits_last: bool,
    loudness: i32,
}

impl Header {
    pub fn read(bits: &mut Bits, kind: Kind) -> Result<Self> {
        let size = (kind.lines() - 1).ilog2().clamp(4, 9);
        let count = 2 * (bits.number(size) + 1);
        let low_bits_last = bits.flag();
        let loudness = bits.number(8) as i32;
        if count > kind.lines() {
            return Err(DAMAGED);
        }
        Ok(Header { count, low_bits_last, loudness })
    }
}

/// Reads the lines. The packet has this many bytes, and sounds go up to the line `end`.
pub fn read(
    bits: &mut Bits,
    kind: Kind,
    header: &Header,
    bytes: usize,
    end: usize,
) -> Result<Vec<f32>> {
    let &Header { count, low_bits_last, loudness } = header;
    let noise = bits.number(3);
    // Packets with a high bitrate have other tables
    let rate = kind.rate.min(4) + usize::from(kind.rate == 6);
    let many = bytes > 20 * (1 + rate) && kind.rate < 6;
    let most = if kind.is_high() { 22 } else { 14 };

    let mut lines = vec![0.0; kind.lines()];
    let mut seed = 0u16;
    let mut state = 0;
    for i in (0..count).step_by(2) {
        let upper = i >= (kind.lines() + 2) / 2;
        let tables = STATES[512 * usize::from(many) + 256 * usize::from(upper) + state];
        let mut pair = [0i32; 2];
        let (mut table, mut shift) = (0, 0);
        let symbol = loop {
            let symbol = bits.symbol(&LINES[usize::from(tables[table])]);
            if symbol < 16 {
                break symbol;
            }
            if shift >= most {
                return Err(DAMAGED);
            }
            if !(low_bits_last && shift == 0) {
                pair = pair.map(|line| line | i32::from(bits.flag()) << shift);
            }
            shift += 1;
            table = (table + 1).min(3);
        };
        let top = [symbol % 4, symbol / 4];
        for k in 0..2 {
            let line = pair[k] | (top[k] as i32) << shift;
            lines[i + k] = if line != 0 && bits.flag() { -line } else { line } as f32;
            seed = seed.wrapping_add((line & 0x7fff).wrapping_mul((i + k) as i32) as u16);
        }
        let new = if table > 1 { 12 + table } else { 1 + (top[0] + top[1]) * (table + 1) };
        state = ((state << 4) + new) & 0xff;
    }

    if low_bits_last {
        read_low_bits(bits, &mut lines[..count], &mut seed);
    } else {
        read_fractions(bits, kind, &mut lines[..count]);
    }

    let offset = (105 + 5 * (1 + rate) + (8 * bytes / (10 * (1 + rate))).min(115))
        .min(if kind.rate == 6 { 181 } else { 255 });
    let factor = 10f32.powf((loudness - offset as i32) as f32 / 28.0);
    let is_silent = count == 2 && lines[..2] == [0.0; 2] && loudness == 0 && noise == 7;
    lines[..count].iter_mut().for_each(|line| *line *= factor);
    if !is_silent {
        add_noise(kind, &mut lines[..], end, factor * (8 - noise) as f32 / 16.0, seed);
    }
    Ok(lines)
}

/// Reads the lowest bits of the lines that are large.
fn read_low_bits(bits: &mut Bits, lines: &mut [f32], seed: &mut u16) {
    let mut left = bits.remaining();
    let mut next = || {
        left = left.checked_sub(1)?;
        Some(bits.flag())
    };
    for (i, pair) in lines.chunks_exact_mut(2).enumerate() {
        if pair.iter().all(|line| line.abs() < 4.0) {
            continue;
        }
        for (k, line) in pair.iter_mut().enumerate() {
            match next() {
                None => return,
                Some(false) => continue,
                Some(true) => {}
            }
            *line += if *line == 0.0 {
                let Some(negative) = next() else { return };
                if negative {
                    -1.0
                } else {
                    1.0
                }
            } else {
                line.signum()
            };
            *seed = seed.wrapping_add((2 * i + k) as u16);
        }
    }
}

/// The bits that are left make the lines more exact.
fn read_fractions(bits: &mut Bits, kind: Kind, lines: &mut [f32]) {
    let mut left = bits.remaining();
    let (rounds, mut to_zero, mut away) =
        if kind.is_high() { (20, 0.25, 0.25) } else { (1, 3.0 / 16.0, 5.0 / 16.0) };
    for _ in 0..rounds {
        for line in lines.iter_mut().filter(|line| **line != 0.0) {
            if left == 0 {
                return;
            }
            left -= 1;
            let up = bits.flag();
            let step = if up == (*line > 0.0) { away } else { to_zero };
            *line += if up { step } else { -step };
        }
        to_zero /= 2.0;
        away /= 2.0;
    }
}

/// Fills gaps between the lines with noise.
fn add_noise(kind: Kind, lines: &mut [f32], end: usize, loudness: f32, mut seed: u16) {
    let width = [1, 1, 2, 3][kind.length];
    let start = 6 * (1 + kind.length) - width;
    let was_zero: Vec<bool> = lines.iter().map(|&line| line == 0.0).collect();
    let mut zeros = 0;
    for i in start..end + width {
        zeros = if i >= end || was_zero[i] { zeros + 1 } else { 0 };
        if zeros > 2 * width {
            seed = seed.wrapping_mul(31821).wrapping_add(13849);
            lines[i - width] = if seed >> 15 == 1 { -loudness } else { loudness };
        }
    }
}
