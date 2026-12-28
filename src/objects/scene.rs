//! Keeps where the objects of a stream are, and puts them into frames.

use super::metadata::{Metadata, Use};
use super::{Move, Object, Place};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use std::collections::VecDeque;

/// The objects of a stream.
#[derive(Clone, Debug)]
pub(crate) struct Scene {
    channels: Vec<Channel>,
}

#[derive(Clone, Debug)]
struct Channel {
    is_for: Use,
    /// Where it is, or goes to. There is none before the first one is known.
    place: Option<Place>,
    /// Moves that did not start yet. The start is from the start of the next frame.
    next: VecDeque<Move>,
    /// The loudness of a channel for a speaker, where it goes to, and how many samples are left until
    /// it is there.
    gain: f32,
    goal: f32,
    left: usize,
}

impl Scene {
    pub fn new(uses: &[Use]) -> Self {
        let channel = |&is_for: &Use| Channel {
            is_for,
            place: None,
            next: VecDeque::new(),
            gain: 0.0,
            goal: 0.0,
            left: 0,
        };
        Scene { channels: uses.iter().map(channel).collect() }
    }

    /// Whether the channels are for the same things.
    pub fn has_uses(&self, uses: &[Use]) -> bool {
        self.uses().eq(uses.iter().copied())
    }

    /// What each channel is for.
    pub fn uses(&self) -> impl Iterator<Item = Use> + '_ {
        self.channels.iter().map(|channel| channel.is_for)
    }

    /// Adds what a packet says. `offset` is how many samples later than the start of the next frame
    /// it counts.
    pub fn add(&mut self, metadata: &Metadata, offset: usize) {
        for update in &metadata.updates {
            for (channel, place) in self.channels.iter_mut().zip(&update.places) {
                let start = offset + update.start;
                // New metadata replaces what was said for the same time.
                while channel.next.back().is_some_and(|next| next.start >= start) {
                    channel.next.pop_back();
                }
                let last = channel.next.back().map(|next| next.place).or(channel.place);
                let silent = Place { gain: 0.0, ..last.unwrap_or(Place::MIDDLE) };
                let place = place.unwrap_or(silent);
                // Encoders say the same again from time to time.
                if last != Some(place) {
                    channel.next.push_back(Move { start, duration: update.duration, place });
                }
            }
        }
    }

    /// Makes a frame. `sounds` has the samples of each channel.
    pub fn build(&mut self, sample_rate: u32, sounds: Vec<Vec<f32>>) -> Result<Frame> {
        if sounds.len() < self.channels.len() {
            return Err(DecodeError::Invalid("a stream has more places than objects"));
        }
        let mut speakers: Vec<Speaker> = Vec::new();
        let mut channels: Vec<Vec<f32>> = Vec::new();
        let mut objects = Vec::new();
        for (channel, mut samples) in self.channels.iter_mut().zip(sounds) {
            let is_first = channel.place.is_none();
            let mut moves = Vec::new();
            while channel.next.front().is_some_and(|next| next.start < samples.len()) {
                moves.extend(channel.next.pop_front());
            }
            for next in &mut channel.next {
                next.start -= samples.len();
            }
            if is_first {
                // The first place is also the one before it.
                match moves.first_mut().or(channel.next.front_mut()) {
                    Some(first) => (first.start, first.duration) = (0, 0),
                    None => moves.push(Move { start: 0, duration: 0, place: Place::MIDDLE }),
                }
                if moves.is_empty() {
                    moves.extend(channel.next.pop_front());
                }
            }
            if let Some(last) = moves.last() {
                channel.place = Some(last.place);
            }
            match channel.is_for {
                Use::Object => objects.push(Object { samples, moves }),
                Use::Speaker(speaker) => {
                    channel.change_loudness(&mut samples, &moves);
                    // There can be more channels for the same speaker.
                    match speakers.iter().position(|&other| other == speaker) {
                        Some(i) => {
                            channels[i].iter_mut().zip(&samples).for_each(|(a, b)| *a += b);
                        }
                        None => {
                            speakers.push(speaker);
                            channels.push(samples);
                        }
                    }
                }
            }
        }
        Ok(Frame::new(sample_rate, &speakers, channels).with_objects(objects))
    }
}

impl Channel {
    fn change_loudness(&mut self, samples: &mut [f32], moves: &[Move]) {
        let mut moves = moves.iter().peekable();
        for (i, sample) in samples.iter_mut().enumerate() {
            while let Some(next) = moves.next_if(|next| next.start <= i) {
                self.goal = next.place.gain;
                self.left = next.duration + 1;
            }
            if self.left > 0 {
                self.gain += (self.goal - self.gain) / self.left as f32;
                self.left -= 1;
            }
            *sample *= self.gain;
        }
    }
}
