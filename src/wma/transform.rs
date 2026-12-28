//! The last step of WMA Standard and Professional: it turns the lines of blocks with different
//! sizes into samples.

use crate::dct::Dct4;
use std::f32::consts::PI;

/// Does the transform (an inverse MDCT with a sine window) for blocks of some sizes.
#[derive(Clone, Debug)]
pub(crate) struct Transform {
    /// From the largest size to the smallest one, each half of the one before. They come with a
    /// window, which rises over the size.
    sizes: Vec<(Dct4, Vec<f32>)>,
    largest: usize,
}

/// The sum of the blocks of one channel.
#[derive(Clone, Debug)]
pub(crate) struct Overlap {
    /// The samples of this frame and what is already there of the next one.
    sum: Vec<f32>,
    /// The end of the last block, which is symmetric, so this is one half of it. How it fades out
    /// depends on the next block.
    end: Vec<f32>,
}

impl Overlap {
    pub fn new(frame: usize) -> Self {
        Overlap { sum: vec![0.0; 2 * frame], end: Vec::with_capacity(frame / 2) }
    }

    pub fn clear(&mut self) {
        self.sum.fill(0.0);
        self.end.clear();
    }

    /// Takes the samples of a frame that is complete.
    pub fn take(&mut self) -> Vec<f32> {
        let frame = self.sum.len() / 2;
        let samples = self.sum[..frame].to_vec();
        self.sum.copy_within(frame.., 0);
        self.sum[frame..].fill(0.0);
        samples
    }
}

impl Transform {
    pub fn new(largest: usize, count: usize) -> Self {
        let size = |i| {
            let size = largest >> i;
            let step = PI / (2 * size) as f32;
            let window = (0..size).map(|i| ((i as f32 + 0.5) * step).sin()).collect();
            (Dct4::new(size), window)
        };
        Transform { sizes: (0..count).map(size).collect(), largest }
    }

    /// Adds a block that starts at sample `start` of the frame. The lines are used up. The sound
    /// comes out with a delay of half a frame.
    pub fn add(&mut self, lines: &mut [f32], start: usize, overlap: &mut Overlap) {
        let size = lines.len();
        let place = |size: usize| (self.largest / size).trailing_zeros() as usize;
        self.sizes[place(size)].0.run(lines);
        let (end, begin) = lines.split_at(size / 2);
        // The last block fades out while this one fades in, over the size of the smaller one. The
        // border is in the middle. Around it, the part of each block is symmetric.
        let last = &overlap.end;
        let half = if last.is_empty() { size / 2 } else { last.len().min(size / 2) };
        let (quiet, loud) = self.sizes[place(2 * half)].1.split_at(half);
        let (before, after) = overlap.sum.split_at_mut(self.largest / 2 + start);
        let before = &mut before[start..];
        for i in 0..half {
            let (quiet, loud, begin) = (quiet[half - 1 - i], loud[i], begin[size / 2 - 1 - i]);
            let last = last.get(i).copied().unwrap_or(0.0);
            let now = before.len() - 1 - i;
            before[now] += begin * quiet - last * loud;
            after[i] -= last * quiet + begin * loud;
        }
        // Outside of the part that fades
        for (now, last) in before.iter_mut().rev().zip(last).skip(half) {
            *now -= last;
        }
        for (now, begin) in after.iter_mut().zip(begin.iter().rev()).skip(half) {
            *now -= begin;
        }
        overlap.end.clear();
        overlap.end.extend_from_slice(end);
    }

    /// Lets the last block fade out and gives the rest of the sound, which is half a frame.
    pub fn finish(&mut self, overlap: &mut Overlap) -> Vec<f32> {
        let size = (2 * overlap.end.len()).max(self.largest >> (self.sizes.len() - 1));
        self.add(&mut vec![0.0; size], 0, overlap);
        let mut rest = overlap.take();
        rest.truncate(self.largest / 2);
        rest
    }
}
