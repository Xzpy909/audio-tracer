//! Floors: the rough shape of the spectrum.

use super::bits::{length, BitReader};
use super::codebook::Codebook;
use crate::error::{DecodeError, Result};
use std::f32::consts::{LN_10, PI};

#[derive(Debug)]
pub(super) enum Floor {
    Curve(Curve),
    Lines(Lines),
}

/// Floor 0, which only very old encoders used.
#[derive(Debug)]
pub(super) struct Curve {
    order: usize,
    amplitude_bits: u32,
    amplitude_offset: f32,
    books: Vec<usize>,
    /// For each line of the short and the long blocks: the cosine of its place on the Bark scale.
    places: [Vec<f32>; 2],
}

/// Floor 1, made of straight lines.
#[derive(Debug)]
pub(super) struct Lines {
    /// The class of each partition.
    partitions: Vec<usize>,
    classes: Vec<Class>,
    multiplier: usize,
    /// Where the lines meet.
    points: Vec<usize>,
    /// The points from the left to the right.
    order: Vec<usize>,
    /// For each point from the third one: the nearest points before it in the list, to the left
    /// and to the right.
    neighbors: Vec<(usize, usize)>,
}

#[derive(Debug)]
struct Class {
    dimensions: usize,
    subclass_bits: u32,
    main_book: usize,
    books: Vec<Option<usize>>,
}

const NO_BOOK: DecodeError = DecodeError::Invalid("a Vorbis codebook is missing");

impl Floor {
    pub fn read(
        bits: &mut BitReader,
        books: &[Codebook],
        rate: u32,
        lines: [usize; 2],
    ) -> Result<Self> {
        match bits.bits(16)? {
            0 => Ok(Floor::Curve(Curve::read(bits, books, rate, lines)?)),
            1 => Ok(Floor::Lines(Lines::read(bits, books)?)),
            _ => Err(DecodeError::Invalid("a Vorbis floor has an unknown kind")),
        }
    }

    /// Reads the shape for a block and writes it to `spectrum`. Gives whether there is one, as the
    /// channel is silent otherwise.
    pub fn decode(
        &self,
        bits: &mut BitReader,
        books: &[Codebook],
        long: bool,
        spectrum: &mut [f32],
    ) -> bool {
        // If a packet ends here, that means silence as well.
        let result = match self {
            Floor::Curve(floor) => floor.decode(bits, books, long, spectrum),
            Floor::Lines(floor) => floor.decode(bits, books, spectrum),
        };
        result.unwrap_or(false)
    }
}

impl Curve {
    fn read(
        bits: &mut BitReader,
        books: &[Codebook],
        rate: u32,
        lines: [usize; 2],
    ) -> Result<Self> {
        let order = bits.size(8)?;
        let curve_rate = bits.bits(16)? as f32;
        let map_size = bits.size(16)?;
        let amplitude_bits = bits.bits(6)?;
        let amplitude_offset = bits.bits(8)? as f32;
        let count = bits.size(4)? + 1;
        let numbers: Vec<usize> = (0..count).map(|_| bits.size(8)).collect::<Result<_>>()?;
        let usable = |&i: &usize| books.get(i).is_some_and(Codebook::has_numbers);
        if !numbers.iter().all(usable) {
            return Err(NO_BOOK);
        }
        if order == 0 || curve_rate == 0.0 || map_size == 0 || amplitude_bits > 32 || rate == 0 {
            return Err(DecodeError::Invalid("a Vorbis floor has bad settings"));
        }
        let bark = |f: f32| {
            13.1 * (0.00074 * f).atan() + 2.24 * (0.0000000185 * f * f).atan() + 0.0001 * f
        };
        let places = lines.map(|lines| {
            let place = |i: usize| {
                let place = bark(curve_rate * i as f32 / (2 * lines) as f32) * map_size as f32
                    / bark(0.5 * curve_rate);
                let place = (place as usize).min(map_size - 1);
                (PI * place as f32 / map_size as f32).cos()
            };
            (0..lines).map(place).collect()
        });
        Ok(Curve { order, amplitude_bits, amplitude_offset, books: numbers, places })
    }

    fn decode(
        &self,
        bits: &mut BitReader,
        books: &[Codebook],
        long: bool,
        spectrum: &mut [f32],
    ) -> Result<bool> {
        let amplitude = bits.bits(self.amplitude_bits)?;
        if amplitude == 0 {
            return Ok(false);
        }
        let number = bits.size(length(self.books.len()))?;
        let book = &books[*self.books.get(number).ok_or(NO_BOOK)?];
        let mut coefficients = Vec::with_capacity(self.order + book.dimensions);
        let mut last = 0.0;
        while coefficients.len() < self.order {
            coefficients.extend(book.numbers(bits)?.iter().map(|number| number + last));
            last = *coefficients.last().unwrap();
        }
        coefficients.truncate(self.order);
        coefficients.iter_mut().for_each(|value| *value = 2.0 * value.cos());

        let largest = ((1u64 << self.amplitude_bits) - 1) as f32;
        let amplitude = amplitude as f32 * self.amplitude_offset / largest;
        let mut known = (f32::NAN, 0.0);
        for (value, &place) in spectrum.iter_mut().zip(&self.places[usize::from(long)]) {
            // Many lines after each other have the same place.
            if known.0 != place {
                let product = |start: usize| -> f32 {
                    let factors = coefficients[start..].iter().step_by(2);
                    factors.map(|c| (c - 2.0 * place) * (c - 2.0 * place)).product()
                };
                let (even, odd) = (product(0), product(1.min(self.order)));
                let sum = if self.order % 2 == 1 {
                    odd * (1.0 - place * place) + even / 4.0
                } else {
                    odd * (1.0 - place) / 2.0 + even * (1.0 + place) / 2.0
                };
                // From decibels to a factor
                let size = LN_10 / 20.0 * (amplitude / sum.sqrt() - self.amplitude_offset);
                known = (place, size.exp().min(1e9));
            }
            *value = known.1;
        }
        Ok(true)
    }
}

impl Lines {
    fn read(bits: &mut BitReader, books: &[Codebook]) -> Result<Self> {
        let count = bits.size(5)?;
        let partitions: Vec<usize> = (0..count).map(|_| bits.size(4)).collect::<Result<_>>()?;
        let classes = partitions.iter().max().map_or(0, |&highest| highest + 1);
        let classes: Vec<Class> = (0..classes)
            .map(|_| {
                let dimensions = bits.size(3)? + 1;
                let subclass_bits = bits.bits(2)?;
                let main_book = if subclass_bits > 0 { bits.size(8)? } else { 0 };
                let numbers: Vec<Option<usize>> = (0..1 << subclass_bits)
                    .map(|_| Ok(bits.size(8)?.checked_sub(1)))
                    .collect::<Result<_>>()?;
                let missing = |i: &usize| *i >= books.len();
                if (subclass_bits > 0 && missing(&main_book))
                    || numbers.iter().flatten().any(missing)
                {
                    return Err(NO_BOOK);
                }
                Ok(Class { dimensions, subclass_bits, main_book, books: numbers })
            })
            .collect::<Result<_>>()?;
        let multiplier = bits.size(2)? + 1;
        let size = bits.bits(4)?;
        let mut points = vec![0, 1 << size];
        for &class in &partitions {
            for _ in 0..classes[class].dimensions {
                points.push(bits.size(size)?);
            }
        }
        let mut order: Vec<usize> = (0..points.len()).collect();
        order.sort_by_key(|&i| points[i]);
        if order.windows(2).any(|pair| points[pair[0]] == points[pair[1]]) {
            return Err(DecodeError::Invalid("a Vorbis floor has a point twice"));
        }
        let neighbors = (2..points.len())
            .map(|i| {
                let left = (0..i).filter(|&j| points[j] < points[i]).max_by_key(|&j| points[j]);
                let right = (0..i).filter(|&j| points[j] > points[i]).min_by_key(|&j| points[j]);
                left.zip(right).ok_or(DecodeError::Invalid("a Vorbis floor has a bad point"))
            })
            .collect::<Result<_>>()?;
        Ok(Lines { partitions, classes, multiplier, points, order, neighbors })
    }

    fn decode(
        &self,
        bits: &mut BitReader,
        books: &[Codebook],
        spectrum: &mut [f32],
    ) -> Result<bool> {
        if !bits.flag()? {
            return Ok(false);
        }
        let range = [256, 128, 86, 64][self.multiplier - 1];
        let mut heights = Vec::with_capacity(self.points.len());
        heights.push(bits.size(length(range - 1))?);
        heights.push(bits.size(length(range - 1))?);
        for &class in &self.partitions {
            let class = &self.classes[class];
            let mut choice = match class.subclass_bits {
                0 => 0,
                _ => books[class.main_book].entry(bits)?,
            };
            for _ in 0..class.dimensions {
                let book = class.books[choice & (class.books.len() - 1)];
                choice >>= class.subclass_bits;
                heights.push(book.map_or(Ok(0), |book| books[book].entry(bits))?);
            }
        }

        // Each height is stored as the difference to a line between its neighbors.
        let mut used = vec![false; heights.len()];
        used[..2].fill(true);
        for (i, &(left, right)) in (2..).zip(&self.neighbors) {
            let guess = {
                let (x0, x1) = (self.points[left] as i64, self.points[right] as i64);
                let (y0, y1) = (heights[left] as i64, heights[right] as i64);
                let change = (y1 - y0).abs() * (self.points[i] as i64 - x0) / (x1 - x0);
                (if y1 < y0 { y0 - change } else { y0 + change }) as usize
            };
            let stored = heights[i];
            if stored == 0 {
                heights[i] = guess;
                continue;
            }
            (used[left], used[right], used[i]) = (true, true, true);
            let (above, below) = (range.saturating_sub(guess), guess);
            heights[i] = if stored >= 2 * above.min(below) {
                if above > below {
                    stored
                } else {
                    (guess + above).saturating_sub(stored + 1)
                }
            } else if stored % 2 == 1 {
                guess - stored.div_ceil(2)
            } else {
                guess + stored / 2
            }
            .min(range - 1);
        }

        let (mut x, mut y) = (0, heights[0] * self.multiplier);
        for &i in self.order.iter().skip(1).filter(|&&i| used[i]) {
            let (next_x, next_y) = (self.points[i], heights[i] * self.multiplier);
            draw(spectrum, (x, y), (next_x, next_y));
            (x, y) = (next_x, next_y);
        }
        if let Some(rest) = spectrum.get_mut(x..) {
            rest.fill(LOUDNESS[y]);
        }
        Ok(true)
    }
}

/// Draws a line, without its last point. It is made with whole numbers, so that all decoders have
/// the same.
fn draw(spectrum: &mut [f32], from: (usize, usize), to: (usize, usize)) {
    let width = to.0 - from.0;
    let up = to.1 >= from.1;
    let height = to.1.abs_diff(from.1);
    let (step, part) = (height / width, height % width);
    let (mut y, mut error) = (from.1, 0);
    let end = to.0.min(spectrum.len());
    for value in spectrum.get_mut(from.0..end).unwrap_or(&mut []) {
        *value = LOUDNESS[y];
        error += part;
        let mut change = step;
        if error >= width {
            error -= width;
            change += 1;
        }
        // The step after the last point can go too far.
        y = if up { y + change } else { y.saturating_sub(change) };
    }
}

/// The factors for all heights, in steps of 35/64 decibels.
static LOUDNESS: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| 10f64.powf((i as f64 - 255.0) * 35.0 / 64.0 / 20.0) as f32)
});
