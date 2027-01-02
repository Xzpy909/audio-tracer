//! Knows when nobody speaks. Then packets come only from time to time, to describe the noise.

use super::fixed::{div, mul, shift16};
use super::Kind;

/// What the decoder is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Speech,
    Noise,
    /// The noise gets quieter, as nothing came for a long time.
    Fading,
}

#[derive(Clone, Debug)]
pub struct Pause {
    /// The state of the last packet.
    pub state: State,
    /// The packets since the last one that describes the noise.
    since_last: i16,
    /// One divided by the time between two of them.
    pace: i16,
    /// The packets until the encoder stops to send speech.
    hangover: i16,
    elapsed: i16,
    hangover_ended: bool,
    updated: bool,
    /// Whether this packet is for noise, and whether it has the description.
    pub describes: bool,
    pub has_data: bool,
}

impl Pause {
    pub fn new(state: State) -> Self {
        Pause {
            state,
            since_last: 0,
            pace: 1 << 13,
            hangover: 7,
            elapsed: i16::MAX,
            hangover_ended: false,
            updated: false,
            describes: false,
            has_data: false,
        }
    }

    /// Decides what to do with a packet.
    pub fn next_state(&mut self, kind: Kind) -> State {
        let described = matches!(kind, Kind::NoiseStart | Kind::Noise | Kind::BadNoise);
        let quiet = self.state != State::Speech;
        let state = if described || quiet && matches!(kind, Kind::Missing | Kind::BadSpeech) {
            let goes_on = matches!(kind, Kind::BadNoise | Kind::NoiseStart | Kind::Missing);
            self.since_last += 1;
            if self.state == State::Fading && goes_on || kind != Kind::Noise && self.since_last > 50
            {
                State::Fading
            } else {
                State::Noise
            }
        } else {
            self.since_last = 0;
            State::Speech
        };

        // Follows what the encoder does.
        if !self.updated && kind == Kind::Noise {
            self.elapsed = 0;
        }
        self.elapsed = self.elapsed.saturating_add(1);
        self.hangover_ended = false;
        if !described && (kind != Kind::Missing || state == State::Speech) {
            self.hangover = 7;
        } else if self.elapsed > 30 {
            self.hangover_ended = true;
            self.elapsed = 0;
            self.hangover = 0;
        } else if self.hangover == 0 {
            self.elapsed = 0;
        } else {
            self.hangover -= 1;
        }

        if state != State::Speech {
            self.describes = described;
            self.has_data = kind == Kind::Noise;
            self.hangover_ended &= kind != Kind::BadNoise;
        }
        state
    }

    /// Whether the noise is like the last packets of speech.
    pub fn starts_from_speech(&self) -> bool {
        self.hangover_ended && self.describes
    }

    /// Whether there is nothing older that the noise could come from.
    pub fn is_first(&self) -> bool {
        !self.updated || self.state == State::Speech
    }

    /// Takes the time that the last description was for. The next will be for the same.
    pub fn set_pace(&mut self) {
        let time = self.since_last.min(32);
        self.since_last = 0;
        self.pace = if time >= 2 { div(1 << 10, shift16(time, 10)) } else { 1 << 14 };
    }

    /// How much of the new description is used already, up to 16384.
    pub fn place(&self, ahead: i16) -> i16 {
        mul(shift16(self.since_last + ahead, 10), self.pace).min(1024) * 16
    }

    /// Ends a packet of noise. Returns whether it has to get quieter.
    pub fn fade(&mut self, state: State) -> bool {
        if state == State::Fading {
            let time = if self.since_last <= 0 { 8 } else { self.since_last.min(32) };
            self.pace = div(1 << 10, shift16(time, 10));
            self.since_last = 0;
        }
        if self.describes && (self.has_data || self.hangover_ended) {
            self.since_last = 0;
            self.updated = true;
        }
        state == State::Fading
    }
}
