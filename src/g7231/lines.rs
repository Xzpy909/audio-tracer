//! The line frequencies and the filter that they describe.

use super::tables::{LINES_0, LINES_1, LINES_2, MEAN};
use super::{limited, rounded, ORDER};

type Lines = [i16; ORDER];

/// Reads the lines, which are stored as a difference to those of the last packet.
pub fn decode(code: u32, last: &Lines) -> Lines {
    let code = code as usize;
    let new = LINES_0[code >> 16].iter().chain(&LINES_1[code >> 8 & 255]);
    let new: Vec<i16> = new.chain(&LINES_2[code & 255]).copied().collect();
    with_distances(next(last, &new, 12288), 256).unwrap_or(*last)
}

/// Lines for a lost packet, which move to the mean.
pub fn guessed(last: &Lines) -> Lines {
    with_distances(next(last, &[0; ORDER], 23552), 512).unwrap_or(*last)
}

fn next(last: &Lines, new: &[i16], factor: i32) -> Lines {
    std::array::from_fn(|i| {
        let mean = i32::from(MEAN[i]);
        let old = ((i32::from(last[i]) - mean) * factor + (1 << 14)) >> 15;
        limited(mean + old + i32::from(new[i]))
    })
}

/// Moves lines apart that are too close. Gives nothing if this does not work out.
fn with_distances(mut lines: Lines, distance: i32) -> Option<Lines> {
    for _ in 0..10 {
        lines[0] = lines[0].max(0x180);
        lines[ORDER - 1] = lines[ORDER - 1].min(0x7e00);
        for i in 1..ORDER {
            let missing = distance + i32::from(lines[i - 1]) - i32::from(lines[i]);
            if missing > 0 {
                lines[i - 1] = limited(i32::from(lines[i - 1]) - (missing >> 1));
                lines[i] = limited(i32::from(lines[i]) + (missing >> 1));
            }
        }
        if lines.windows(2).all(|x| i32::from(x[1]) - i32::from(x[0]) >= distance - 4) {
            return Some(lines);
        }
    }
    None
}

/// The lines for a part of a packet.
pub fn between(last: &Lines, new: &Lines, part: usize) -> Lines {
    let weight = 8192 * (part as i32 + 1);
    std::array::from_fn(|i| {
        let sum = i32::from(last[i]) * (32768 - weight) + i32::from(new[i]) * weight;
        rounded(2 * sum)
    })
}

/// The factors of the filter with 13 bits for the fraction.
pub fn filter(lines: &Lines) -> [i16; ORDER] {
    // Each pair of lines makes two polynomials
    let product = |first: usize| {
        let mut product = [0; ORDER / 2 + 3];
        product[2] = 1i64 << 30;
        // One bit of the fraction gets lost for each pair, like in the standard
        // Only the first half, as the second is the same backwards
        for lines in lines.chunks_exact(2) {
            let factor = -cosine(lines[first]);
            for i in (2..ORDER / 2 + 3).rev() {
                product[i] =
                    ((product[i] + product[i - 2]) >> 1) + ((product[i - 1] * factor) >> 15);
            }
        }
        product
    };
    let (even, odd) = (product(0), product(1));
    let rounded = |sum: i64| -(((sum >> 12) + 1) >> 1) as i16;
    let mut filter = [0; ORDER];
    for i in 0..ORDER / 2 {
        let sum = even[i + 3] + even[i + 2];
        let difference = odd[i + 3] - odd[i + 2];
        filter[i] = rounded(sum + difference);
        filter[ORDER - 1 - i] = rounded(sum - difference);
    }
    filter
}

/// The cosine of a line frequency with 15 bits for the fraction, from a table with 512 steps.
fn cosine(line: i16) -> i64 {
    let (step, rest) = (i32::from(line >> 7), i64::from(line & 127));
    let at = |step: i32| {
        let angle = f64::from(step) * std::f64::consts::TAU / 512.0;
        (angle.cos() * 16384.0).round() as i64
    };
    let (a, b) = (at(step), at(step + 1));
    ((a << 8) + (b - a) * (2 * rest + 1) + 64) >> 7
}
