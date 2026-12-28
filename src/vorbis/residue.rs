//! Residues: the fine structure of the spectrum.

use super::bits::BitReader;
use super::codebook::Codebook;
use crate::error::{DecodeError, Result};

#[derive(Debug)]
pub(super) struct Residue {
    kind: u32,
    start: usize,
    end: usize,
    partition: usize,
    /// For each class, the codebooks of the eight passes.
    classes: Vec<[Option<usize>; 8]>,
    class_book: usize,
}

impl Residue {
    pub fn read(bits: &mut BitReader, books: &[Codebook]) -> Result<Self> {
        let kind = bits.bits(16)?;
        if kind > 2 {
            return Err(DecodeError::Invalid("a Vorbis residue has an unknown kind"));
        }
        let (start, end) = (bits.size(24)?, bits.size(24)?);
        let partition = bits.size(24)? + 1;
        let count = bits.size(6)? + 1;
        let class_book = bits.size(8)?;
        let passes: Vec<u32> = (0..count)
            .map(|_| {
                let low = bits.bits(3)?;
                let high = if bits.flag()? { bits.bits(5)? } else { 0 };
                Ok(high << 3 | low)
            })
            .collect::<Result<_>>()?;
        let mut classes = vec![[None; 8]; count];
        for (class, passes) in classes.iter_mut().zip(passes) {
            for (pass, book) in class.iter_mut().enumerate() {
                if passes >> pass & 1 == 1 {
                    let number = bits.size(8)?;
                    if !books.get(number).is_some_and(Codebook::has_numbers) {
                        return Err(DecodeError::Invalid("a Vorbis codebook has no numbers"));
                    }
                    *book = Some(number);
                }
            }
        }
        if books.get(class_book).is_none_or(|book| book.dimensions == 0) {
            return Err(DecodeError::Invalid("a Vorbis codebook is missing"));
        }
        Ok(Residue { kind, start, end, partition, classes, class_book })
    }

    /// Reads the spectra of channels. The ones that are `None` are silent. If a packet ends early,
    /// the rest stays at 0.
    pub fn decode(
        &self,
        bits: &mut BitReader,
        books: &[Codebook],
        spectra: &mut [Option<&mut [f32]>],
        lines: usize,
        space: &mut Vec<f32>,
    ) {
        if self.kind < 2 {
            let mut used: Vec<&mut [f32]> =
                spectra.iter_mut().flatten().map(|s| &mut **s).collect();
            let _ = self.decode_vectors(bits, books, &mut used, lines);
            return;
        }
        // All channels are in one vector, with one line for each in turn.
        let channels = spectra.len();
        if spectra.iter().all(Option::is_none) {
            return;
        }
        space.clear();
        space.resize(lines * channels, 0.0);
        let _ = self.decode_vectors(bits, books, &mut [space], lines * channels);
        for (channel, spectrum) in spectra.iter_mut().enumerate() {
            for (to, from) in spectrum
                .iter_mut()
                .flat_map(|s| s.iter_mut())
                .zip(space[channel..].iter().step_by(channels))
            {
                *to = *from;
            }
        }
    }

    fn decode_vectors(
        &self,
        bits: &mut BitReader,
        books: &[Codebook],
        vectors: &mut [&mut [f32]],
        size: usize,
    ) -> Result<()> {
        let (start, end) = (self.start.min(size), self.end.min(size));
        let partitions = end.saturating_sub(start) / self.partition;
        let class_book = &books[self.class_book];
        let per_code = class_book.dimensions;
        let mut classes = vec![0; (partitions + per_code) * vectors.len()];
        for pass in 0..8 {
            if !self.classes.iter().any(|class| class[pass..].iter().any(Option::is_some)) {
                // Only the first pass has classes, but they may be all there is.
                if pass > 0 {
                    break;
                }
            }
            for first in (0..partitions).step_by(per_code) {
                if pass == 0 {
                    for classes in classes.chunks_exact_mut(partitions + per_code) {
                        let mut code = class_book.entry(bits)?;
                        for class in classes[first..first + per_code].iter_mut().rev() {
                            *class = code % self.classes.len();
                            code /= self.classes.len();
                        }
                    }
                }
                for i in first..(first + per_code).min(partitions) {
                    let place = start + i * self.partition;
                    for (vector, classes) in
                        vectors.iter_mut().zip(classes.chunks_exact(partitions + per_code))
                    {
                        if let Some(book) = self.classes[classes[i]][pass] {
                            let part = &mut vector[place..place + self.partition];
                            self.add_partition(bits, &books[book], part)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn add_partition(&self, bits: &mut BitReader, book: &Codebook, part: &mut [f32]) -> Result<()> {
        if self.kind == 0 {
            // The numbers of a code are spread over the partition.
            let step = part.len() / book.dimensions;
            for start in 0..step {
                let numbers = book.numbers(bits)?;
                for (to, number) in part[start..].iter_mut().step_by(step).zip(numbers) {
                    *to += number;
                }
            }
        } else {
            for part in part.chunks_mut(book.dimensions) {
                for (to, number) in part.iter_mut().zip(book.numbers(bits)?) {
                    *to += number;
                }
            }
        }
        Ok(())
    }
}
