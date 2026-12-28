//! Decoded sound, which is the same for all formats.

use crate::objects::Object;

/// The speaker a channel is for.
///
/// The order is the one that WAV files use. [`Frame`] has its channels in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum Speaker {
    FrontLeft,
    FrontRight,
    FrontCenter,
    /// For low frequencies only.
    LowFrequency,
    BackLeft,
    BackRight,
    /// Between the center and the left speaker.
    FrontLeftOfCenter,
    /// Between the center and the right speaker.
    FrontRightOfCenter,
    BackCenter,
    SideLeft,
    SideRight,
    /// Above the listener.
    TopCenter,
    TopFrontLeft,
    TopFrontCenter,
    TopFrontRight,
    TopBackLeft,
    TopBackCenter,
    TopBackRight,
    TopSideLeft,
    TopSideRight,
    /// Further to the side than the front left speaker.
    WideLeft,
    /// Further to the side than the front right speaker.
    WideRight,
    /// The second one of two channels for low frequencies.
    LowFrequency2,
    /// The stream has the channel, but does not say where it belongs.
    Unknown,
}

impl Speaker {
    /// The usual speakers for a number of channels, if a file does not name them.
    pub(crate) fn usual(channels: usize) -> Vec<Speaker> {
        use Speaker::*;
        let speakers: &[Speaker] = match channels {
            1 => &[FrontCenter],
            2 => &[FrontLeft, FrontRight],
            3 => &[FrontLeft, FrontRight, FrontCenter],
            4 => &[FrontLeft, FrontRight, BackLeft, BackRight],
            5 => &[FrontLeft, FrontRight, FrontCenter, BackLeft, BackRight],
            6 => &[FrontLeft, FrontRight, FrontCenter, LowFrequency, BackLeft, BackRight],
            7 => {
                &[FrontLeft, FrontRight, FrontCenter, LowFrequency, BackCenter, SideLeft, SideRight]
            }
            8 => &[
                FrontLeft,
                FrontRight,
                FrontCenter,
                LowFrequency,
                BackLeft,
                BackRight,
                SideLeft,
                SideRight,
            ],
            _ => return vec![Unknown; channels],
        };
        speakers.to_vec()
    }

    /// The order in which a [`Frame`] has these speakers.
    pub(crate) fn sorted(speakers: &[Speaker]) -> Vec<Speaker> {
        let mut speakers = speakers.to_vec();
        speakers.sort();
        speakers
    }

    /// The speakers for the bits of a mask, as WAV files have it.
    pub(crate) fn named(mask: u32, channels: usize) -> Vec<Speaker> {
        use Speaker::*;
        const SPEAKERS: [Speaker; 18] = [
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
            FrontLeftOfCenter,
            FrontRightOfCenter,
            BackCenter,
            SideLeft,
            SideRight,
            TopCenter,
            TopFrontLeft,
            TopFrontCenter,
            TopFrontRight,
            TopBackLeft,
            TopBackCenter,
            TopBackRight,
        ];
        if mask == 0 {
            return Speaker::usual(channels);
        }
        let named = SPEAKERS.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1);
        let mut speakers: Vec<_> = named.map(|(_, &speaker)| speaker).take(channels).collect();
        speakers.resize(channels, Unknown);
        speakers
    }
}

/// The sound from one packet.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    sample_rate: u32,
    speakers: Vec<Speaker>,
    channels: Vec<Vec<f32>>,
    objects: Vec<Object>,
}

impl Frame {
    /// Sorts the channels by their speaker.
    pub(crate) fn new(sample_rate: u32, speakers: &[Speaker], channels: Vec<Vec<f32>>) -> Self {
        let mut pairs: Vec<_> = speakers.iter().copied().zip(channels).collect();
        pairs.sort_by_key(|pair| pair.0);
        let (speakers, channels) = pairs.into_iter().unzip();
        Frame { sample_rate, speakers, channels, objects: Vec::new() }
    }

    /// Adds objects. They have as many samples as the channels.
    pub(crate) fn with_objects(self, objects: Vec<Object>) -> Self {
        Frame { objects, ..self }
    }

    /// Makes a frame from whole numbers with this many bits.
    pub(crate) fn from_whole(
        sample_rate: u32,
        speakers: &[Speaker],
        channels: &[Vec<i32>],
        depth: u32,
    ) -> Self {
        let channels = channels.iter().map(|channel| from_whole(channel, depth)).collect();
        Frame::new(sample_rate, speakers, channels)
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers the channels are for, in the same order as [`channels`](Self::channels).
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The samples of each channel. They are from -1 to 1, but loud sound can go a bit above.
    pub fn channels(&self) -> &[Vec<f32>] {
        &self.channels
    }

    /// The sounds that have a place in the room instead of a speaker. Only decoders with
    /// `set_objects` give them, and only if it is on. See [`objects`](crate::objects).
    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    /// The number of samples in each channel and each object.
    pub fn len(&self) -> usize {
        let objects = self.objects.iter().map(|object| object.samples.len());
        self.channels.iter().map(Vec::len).chain(objects).next().unwrap_or(0)
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The samples with one for each channel after the other. [`objects`](Self::objects) are not
    /// part of them.
    pub fn to_interleaved(&self) -> Vec<f32> {
        let mut samples = Vec::with_capacity(self.len() * self.channels.len());
        for i in 0..self.len() {
            samples.extend(self.channels.iter().map(|channel| channel[i]));
        }
        samples
    }

    /// Like [`to_interleaved`](Self::to_interleaved), as whole numbers.
    pub fn to_i16(&self) -> Vec<i16> {
        // The conversion limits what is out of range.
        self.to_interleaved().iter().map(|sample| (sample * 32768.0).round() as i16).collect()
    }

    /// Only keeps the samples in this range.
    pub(crate) fn trim(&mut self, start: usize, end: usize) {
        for channel in &mut self.channels {
            channel.truncate(end);
            channel.drain(..start.min(channel.len()));
        }
    }
}

/// Turns whole numbers with this many bits into samples.
pub(crate) fn from_whole(samples: &[i32], depth: u32) -> Vec<f32> {
    let scale = 1.0 / (1u32 << (depth - 1)) as f32;
    samples.iter().map(|&sample| sample as f32 * scale).collect()
}
